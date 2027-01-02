//! The "/" commands of a Work session.

use super::{about, session_path, title, WorkSide};
use crate::chat::api::encode;
use crate::chat::commands::shared::{export, Then};
use crate::chat::commands::eva::Through;
use crate::chat::daemon::{by_words, effort_items, pick_model};
use crate::chat::talk::{Models, Route};
use crate::chat::working::{choose_waiting, NONE};
use crate::chat::{short_folder, show_facts};
use crate::work_cmd::{
    access_summary, attach_command, extract_session_obj, launch_report, map_work_error, parse_attach_command,
    require_session_only, session_detail_path, session_effort, session_model, session_web_url, status_words, str_of,
};
use eva_tui::{Answer, Item, Keys, Paint, Picker, Screen};
use serde_json::{json, Value};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// What OMP calls its levels.
const OMP_LEVELS: [&str; 8] = ["auto", "off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Who said what, whole messages only.
fn said(events: &[Value]) -> Vec<(bool, String)> {
    let mut said: Vec<(bool, String)> = Vec::new();
    for event in events {
        let mine = match str_of(event, &["kind"]) {
            "user_message" => true,
            "assistant_text" => false,
            _ => continue,
        };
        let words = str_of(&event["payload"], &["text", "message"]);
        if !words.is_empty() {
            said.push((mine, words.to_string()));
        }
    }
    said
}

/// A fresh session may reuse an ordinary mode, never the old session's
/// temporary grants. Legacy Turbo sessions have no ordinary mode underneath.
fn one_like(session: &Value) -> Value {
    let word = |name: &str| str_of(session, &[name]);
    let (program, model, effort) = (word("harness"), word("model_override"), word("model_effort"));
    let trust = match word("trust_mode") {
        "read-only" => "read_only",
        mode @ ("read_only" | "strict" | "ask" | "edits" | "experienced_engineer") => mode,
        _ => "strict",
    };
    let mut body = json!({
        "harness": program, "preset": word("preset"), "model_connection": word("model_connection"), "trust_mode": trust,
        "native_tools": session["native_tools"] == true, "advisor": session["advisor"] == true, "worktree": session["worktree"] == true,
        "session_only": true,
    });
    let (place, name) = if word("project_id").is_empty() { ("cwd", word("cwd")) } else { ("project_id", word("project_id")) };
    body[place] = json!(name);
    if program == "omp" {
        if !model.is_empty() {
            body["omp_primary"] = json!({"selector": model, "effort": effort});
        }
        return body;
    }
    let chosen = match (model, effort) {
        ("", "") => return body,
        ("", effort) => format!("thinking:{effort}"),
        (model, "") => model.into(),
        (model, effort) => format!("{model}:{effort}"),
    };
    body["agent_model"] = json!(chosen);
    body
}

impl WorkSide {
    /// Another session of the same project, in this terminal. This one goes on by itself.
    fn go_to<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>, id: &str) -> io::Result<Then> {
        super::open(screen, &self.history, Arc::clone(&self.api), id)?;
        Ok(Then::Leave)
    }

    fn new_session<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) -> io::Result<Then> {
        let ready = self.api.get_json(&session_detail_path(&self.id)).map_err(map_work_error).and_then(|detail| {
            let session = extract_session_obj(&detail);
            if !str_of(session, &["project_id"]).is_empty() {
                require_session_only(&launch_report(self.api.as_ref(), false)?)?;
            }
            Ok(detail)
        });
        let detail = match ready {
            Ok(detail) => detail,
            Err(why) => {
                screen.say(&why, Paint::bad)?;
                return Ok(Then::Stay);
            }
        };
        let session = extract_session_obj(&detail);
        let body = one_like(session);
        if !matches!(body["trust_mode"].as_str(), Some("read_only" | "strict")) {
            let access = str_of(session, &["access", "trust_mode"]);
            let question = format!("Use {access} for the new session too? Previous approvals do not carry over.");
            if screen.choose(&question, &[('y', "Yes"), ('n', "No")], || None)? != Answer::Key('y') {
                screen.say("No new session was started.", Paint::dim)?;
                return Ok(Then::Stay);
            }
        }
        match self.api.post_json("/api/local/work-sessions", &body).map_err(map_work_error) {
            Ok(made) => {
                let id = str_of(extract_session_obj(&made), &["id"]).to_string();
                self.go_to(screen, &id)
            }
            Err(why) => {
                screen.say(&why, Paint::bad)?;
                Ok(Then::Stay)
            }
        }
    }

    fn resume<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) -> io::Result<Then> {
        if let Ok(eva) = crate::chat::daemon::connect() {
            let entries: Vec<_> = crate::front::chats::load_all(&crate::eva_data_dir(), Some(eva.as_ref()))
                .into_iter()
                .filter(|entry| entry.id() != self.id)
                .collect();
            if entries.is_empty() {
                screen.say("There is no other conversation.", Paint::dim)?;
                return Ok(Then::Stay);
            }
            let items = crate::front::chats::items(&entries);
            let Some(chosen) = screen.pick("Go on with which conversation?", Picker::new(items, 0), false)?.made() else { return Ok(Then::Back) };
            return match entries[chosen[0]].clone() {
                crate::front::chats::Entry::Work { work, .. } if !work.of_terminal() => self.go_to(screen, &work.id),
                crate::front::chats::Entry::Work { work, folder, .. } => {
                    crate::front::chats::open_local(screen, &self.history, &work.id, folder)?;
                    screen.say("Back in the conversation from before.", Paint::dim)?;
                    Ok(Then::Stay)
                }
                crate::front::chats::Entry::Local(chat) => {
                    let folder = chat.workspace.map(std::path::PathBuf::from);
                    crate::front::chats::open_local(screen, &self.history, &chat.id, folder)?;
                    screen.say("Back in the conversation from before.", Paint::dim)?;
                    Ok(Then::Stay)
                }
                crate::front::chats::Entry::Chat { agent, id, .. } => {
                    let start = crate::chat::daemon::Start {
                        agent: Some(agent),
                        thread: Some(id),
                        folder: self.folder.clone(),
                        ..Default::default()
                    };
                    match crate::chat::daemon::enter(screen, &self.history, eva, &start, None, !crate::asking_off::started_by_eva())? {
                        Ok(_) => screen.say("Back in the conversation from before.", Paint::dim)?,
                        Err(why) => screen.say(&why, Paint::bad)?,
                    }
                    Ok(Then::Stay)
                }
            };
        }
        let list = match self.api.get_json("/api/local/work-sessions") {
            Ok(list) => list,
            Err(e) => {
                screen.say(&map_work_error(e), Paint::bad)?;
                return Ok(Then::Stay);
            }
        };
        let all: Vec<&Value> = list["sessions"].as_array().into_iter().flatten().filter(|row| str_of(row, &["id"]) != self.id).collect();
        if all.is_empty() {
            screen.say("There is no other session.", Paint::dim)?;
            return Ok(Then::Stay);
        }
        let items = all.iter().map(|row| Item::new(title(row), format!("{} · {}", str_of(row, &["project_name", "cwd"]), status_words(row, 60)))).collect();
        match screen.pick("Go on with which session?", Picker::new(items, 0), false)?.made() {
            Some(chosen) => self.go_to(screen, str_of(all[chosen[0]], &["id"])),
            None => Ok(Then::Stay),
        }
    }

    fn fork<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) -> io::Result<Then> {
        match self.api.post_json(&format!("{}/copy", session_path(&self.id)), &json!({})) {
            Ok(made) => self.go_to(screen, str_of(extract_session_obj(&made), &["id"])),
            Err(e) => {
                screen.say(&map_work_error(e), Paint::bad)?;
                Ok(Then::Stay)
            }
        }
    }

    fn change_queue<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, what: &str) -> io::Result<()> {
        // Empty Enter refers to the displayed row, even if the daemon has moved on since.
        let guide = what == "now" && self.guide_ready();
        if !guide {
            match self.api.get_json(&session_detail_path(&self.id)) {
                Ok(detail) => self.queue = super::queue_of(&detail),
                Err(e) => return screen.say(&map_work_error(e), Paint::bad),
            }
        }
        if self.queue.is_empty() {
            return screen.say(NONE, Paint::dim);
        }
        let (at, act) = match what {
            "now" => (0, 0),
            "back" => (self.queue.len() - 1, 1),
            _ => {
                let rows: Vec<String> = self.queue.iter().map(super::Queued::shown).collect();
                match choose_waiting(screen, &rows, false)? {
                    Some(chosen) => chosen,
                    None => return Ok(()),
                }
            }
        };
        let item = &self.queue[at];
        let id = &item.id;
        if act != 0 && item.files > 0 && !self.attached.contains_key(id) {
            return screen.say("This terminal does not have the original files. The message stays in the queue.", Paint::dim);
        }
        let action = if guide { "guide" } else if act == 0 { "send" } else { "remove" };
        let done = self.post(&format!("queue/{}/{action}", encode(id)), &json!({}));
        match done {
            Ok(res) if act == 0 => {
                if res.get("queue").is_some() {
                    self.numbers.show_queue(super::queue_of(&res));
                }
                screen.say(if item.files > 0 && item.can_guide {
                    "The files go with the next turn."
                } else { "Eva reads this next." }, Paint::dim)
            }
            Ok(res) => {
                if res.get("queue").is_some() {
                    self.numbers.show_queue(super::queue_of(&res));
                }
                let message = self.attached.remove(id).unwrap_or_else(|| item.text.clone().into());
                screen.editor().give_back([message]);
                Ok(())
            }
            Err(why) => screen.say(&why, Paint::bad),
        }
    }

    /// The models of Eva's own list, and what this session uses of them. OMP brings its own list.
    fn eva_models(&self) -> Result<(Models, Route, String, String), String> {
        let detail = self.api.get_json(&session_detail_path(&self.id)).map_err(map_work_error)?;
        let session = extract_session_obj(&detail);
        let preset = str_of(session, &["preset"]).to_string();
        let chosen = str_of(session, &["model_effort"]);
        let chosen = if !chosen.is_empty() { chosen } else { str_of(session, &["agent_model"]).strip_prefix("thinking:").unwrap_or_default() };
        let current = if !chosen.is_empty() { chosen } else { str_of(session, &["current_effort"]) }.to_string();
        let mut models = Models::load(&Through(Arc::clone(&self.api))).map_err(|e| e.message)?;
        models.list.retain(|model| matches!(model.route.engine.as_str(), "harness" | ""));
        let model = if preset.starts_with("lane:") {
            if chosen.is_empty() { preset.clone() } else { format!("{preset}:{chosen}") }
        } else {
            String::new()
        };
        let route = Route { engine: "harness".into(), model, ..Route::default() };
        Ok((models, route, preset, current))
    }

    /// Take this model, or this level, from the next message on.
    fn use_model(&self, preset: &str, level: &str) -> Result<(), String> {
        let thinking = if matches!(level, "" | "default") { String::new() } else { format!("thinking:{level}") };
        let body = json!({"harness": "eva", "preset": preset, "model_connection": "", "agent_model": thinking});
        self.post("choice", &body).map(|_| ())
    }

    fn eva_model<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, wanted: &str) -> io::Result<()> {
        let (models, now, _, _) = match self.eva_models() {
            Ok(found) => found,
            Err(why) => return screen.say(&why, Paint::bad),
        };
        let route = if wanted.is_empty() { pick_model(screen, &models, &now)? } else {
            match by_words(screen, &models, &now, wanted)? {
                Ok(route) => route,
                Err(why) => return screen.say(&why, Paint::bad),
            }
        };
        let Some(route) = route else { return Ok(()) };
        if route.model.is_empty() {
            return screen.say("A session that began with one model keeps to one. /new starts one in Eva's order.", Paint::dim);
        }
        let (base, level) = match route.model.rsplit_once(':') {
            Some((base, lv)) if base.starts_with("lane:") && crate::chat::talk::THINKING.contains(&lv) => (base, lv),
            _ => (route.model.as_str(), ""),
        };
        let preset = if base.starts_with("lane:") { base.to_string() } else { format!("lane:{base}") };
        match self.use_model(&preset, level) {
            Ok(()) => {
                self.facts.model = models.label(&route);
                self.facts.effort = models.level(&route);
                screen.say(&format!("{} answers from the next message on.", models.label(&route)), Paint::dim)
            }
            Err(why) => screen.say(&why, Paint::bad),
        }
    }

    fn choose_effort<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, wanted: &str) -> io::Result<()> {
        let (levels, now, preset, local) = if self.program == "eva" {
            match self.eva_models() {
                Ok((models, route, preset, current)) => {
                    let (levels, local) = models
                        .answering(&route)
                        .map_or((Vec::new(), false), |(model, _)| (model.levels.clone(), model.category == "local"));
                    let level = models.level(&route);
                    let now = if current.is_empty() { level } else { current };
                    (levels, now, preset, local)
                }
                Err(why) => return screen.say(&why, Paint::bad),
            }
        } else {
            match session_effort(self.api.as_ref(), &self.id, None, "") {
                Ok(menu) => (OMP_LEVELS.map(String::from).to_vec(), str_of(&menu, &["effort"]).to_string(), String::new(), false),
                Err(why) => return screen.say(&why, Paint::bad),
            }
        };
        if levels.is_empty() {
            return screen.say("This model has no effort setting here.", Paint::dim);
        }
        let level = if wanted.is_empty() {
            let at = levels.iter().position(|level| *level == now).unwrap_or(0);
            let items = effort_items(&levels, local);
            let Some(chosen) = screen.pick("How long should the model think?", Picker::new(items, at), false)?.made() else { return Ok(()) };
            levels[chosen[0]].clone()
        } else if let Some(level) = levels.iter().find(|level| level.eq_ignore_ascii_case(wanted)) {
            level.clone()
        } else {
            return screen.say(&format!("This model knows these levels: {}.", levels.join(", ")), Paint::dim);
        };
        let done = if self.program == "eva" { self.use_model(&preset, &level) } else { session_effort(self.api.as_ref(), &self.id, None, &level).map(|_| ()) };
        match done {
            Ok(()) => {
                self.facts.effort = level.clone();
                screen.say(&format!("The model thinks with {level} effort from the next message on."), Paint::dim)
            }
            Err(why) => screen.say(&why, Paint::bad),
        }
    }

    fn status<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let detail = match self.api.get_json(&session_detail_path(&self.id)) {
            Ok(detail) => detail,
            Err(e) => return screen.say(&map_work_error(e), Paint::bad),
        };
        let session = extract_session_obj(&detail);
        let waiting = detail.get("queue").and_then(Value::as_array).map_or(0, Vec::len);
        let mut agent = about(session);
        let access = self.api.get_json(&format!("{}/access", session_path(&self.id))).map(|state| access_summary(&state));
        if access.is_ok() {
            agent.pop();
        }
        let mut facts = vec![
            ("Session", format!("{} ({})", title(session), self.id)),
            ("Now", status_words(session, 200)),
            ("Agent", agent[1..].join(" · ")),
            ("Folder", short_folder(Path::new(str_of(session, &["cwd"])))),
        ];
        if let Ok(access) = access {
            facts.push(("Access", access));
        }
        if waiting > 0 {
            facts.push(("Waiting", format!("{waiting} messages")));
        }
        facts.push(("Web app", session_web_url(&self.api.base_url(), &self.id)));
        show_facts(screen, &facts)
    }

    fn choose_model<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let menu = match session_model(self.api.as_ref(), &self.id, None, None) {
            Ok(menu) => menu,
            Err(e) => return screen.say(&e, Paint::bad),
        };
        let now = str_of(&menu, &["current"]);
        let names: Vec<&str> = menu["models"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if names.is_empty() {
            return screen.say(&format!("This session uses {now}. It has no other model to choose from."), Paint::dim);
        }
        let items = names.iter().map(|n| Item::new(*n, "")).collect();
        let at = names.iter().position(|n| *n == now).unwrap_or(0);
        let Some(chosen) = screen.pick("Choose a model. Type to find one.", Picker::new(items, at), false)?.made() else {
            return Ok(());
        };
        match session_model(self.api.as_ref(), &self.id, Some(names[chosen[0]]), None) {
            Ok(done) => screen.say(&format!("Now using {}.", str_of(&done, &["current"])), Paint::dim),
            Err(e) => screen.say(&e, Paint::bad),
        }
    }

    /// A "/" command, also one typed while the work runs.
    pub(super) fn act<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<Then> {
        match name {
            "background" => return Ok(Then::Leave),
            "new" => return self.new_session(screen),
            "resume" => return self.resume(screen),
            "fork" => return self.fork(screen),
            _ => self.change(screen, name, rest)?,
        }
        Ok(Then::Stay)
    }

    fn change<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<()> {
        match name {
            "status" => return self.status(screen),
            "model" if self.program == "eva" => return self.eva_model(screen, rest),
            "model" if rest.is_empty() => return self.choose_model(screen),
            "effort" => return self.choose_effort(screen, rest),
            "queue" if matches!(rest, "" | "now" | "back") => return self.change_queue(screen, rest),
            "export" => {
                let detail = match self.api.get_json(&format!("{}?tail=5000", session_path(&self.id))) {
                    Ok(detail) => detail,
                    Err(e) => return screen.say(&map_work_error(e), Paint::bad),
                };
                let said = said(detail["events"].as_array().map_or(&[][..], Vec::as_slice));
                return export(screen, self.folder.as_deref(), title(extract_session_obj(&detail)), rest, &said);
            }
            _ => {}
        }
        let busy = self.started.load(Ordering::SeqCst) > self.shown;
        match attach_command(self.api.as_ref(), &self.id, busy, parse_attach_command(&format!("/{name} {rest}"))) {
            Ok(Some(said)) => screen.say(&said, Paint::dim),
            Ok(None) if name == "stop" && !busy => screen.say("Eva is not at work.", Paint::dim),
            Ok(None) => Ok(()),
            Err(e) => screen.say(&e, Paint::bad),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_session_is_like_the_one_before_without_its_yes_to_everything() {
        let native = one_like(&json!({
            "id": "ws_1", "project_id": "demo-repo", "cwd": "/home/user/demo-repo", "harness": "eva", "trust_mode": "turbo",
            "native_tools": true, "model_override": "demo-model", "model_effort": "high",
        }));
        assert_eq!((&native["project_id"], &native["cwd"]), (&json!("demo-repo"), &Value::Null));
        assert_eq!((&native["harness"], &native["native_tools"]), (&json!("eva"), &json!(true)), "it can read the project");
        assert_eq!((&native["agent_model"], &native["trust_mode"]), (&json!("demo-model:high"), &json!("strict")));
        assert_eq!(native["session_only"], true);
        let read = one_like(&json!({"project_id":"demo-repo","harness":"eva","trust_mode":"read_only","native_tools":true}));
        assert_eq!(read["trust_mode"], "read_only");
        assert!(native.get("allow_everything").is_none());

        let omp = one_like(&json!({"cwd": "/home/user/demo-repo", "harness": "omp", "trust_mode": "ask", "model_override": "vendor/model", "model_effort": "low"}));
        assert_eq!((&omp["cwd"], &omp["trust_mode"]), (&json!("/home/user/demo-repo"), &json!("ask")));
        assert_eq!((&omp["omp_primary"], omp.get("agent_model")), (&json!({"selector": "vendor/model", "effort": "low"}), None));

        let plain = one_like(&json!({"cwd": "/home/user/demo-repo", "harness": "eva", "trust_mode": "ask", "model_effort": "low"}));
        assert_eq!(plain["agent_model"], "thinking:low");
    }
}
