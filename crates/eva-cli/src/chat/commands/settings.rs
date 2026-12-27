//! /settings: one list of what a person changes, with the value that counts now. A row opens the
//! command that changes it, so every choice has one place.

use super::shared::{asks_now, Modes, Spot, Then};
use super::{look, person, Surface};
use crate::front::models;
use crate::settings_cmd::{self, ValueSource};
use crate::terminal::Wishes;
use crate::{eva_data_dir, web_search_cmd};
use eva_tui::{Choice, Command, Item, Keys, Paint, Picker, Screen};
#[cfg(feature = "full")]
use super::eva::call;
#[cfg(feature = "full")]
use eva_tui::{Row as TableRow, Table, Took};
#[cfg(feature = "full")]
use serde_json::{json, Value};
use std::io::{self, Write};
use std::path::Path;

/// A row: what it is, its value and where that holds, and the command behind it.
struct Row {
    name: &'static str,
    value: String,
    then: (&'static str, &'static str),
}

/// Where the choice of the web search holds.
#[cfg(feature = "full")]
const SEARCHES: &str = "here, new chats and the running Eva";
#[cfg(not(feature = "full"))]
const SEARCHES: &str = "here, and new chats";

/// Where a choice of the model holds, in the words of a person.
fn holds(surface: Surface) -> &'static str {
    match surface {
        Surface::Local => "this chat, and new ones in this folder",
        Surface::Chat => "this chat, and new ones in this window",
        Surface::Work => "this session",
        Surface::Home => "new chats from here",
    }
}

/// Where what Eva asks holds: this chat/session, or the folder / every folder for standing full access.
fn asks_holds(spot: &Spot, asks: &str, data: &Path) -> &'static str {
    if spot.surface == Surface::Work {
        return "this session";
    }
    if asks == eva_approvals::Mode::Full.label() {
        let standing = crate::full_access::Standing::at(&data.join(settings_cmd::SETTINGS_FILE_NAME));
        if standing.understood && standing.always {
            return "every folder";
        }
        if standing.understood && spot.folder.as_deref().is_some_and(|folder| standing.begins(folder) || folder.canonicalize().is_ok_and(|real| standing.begins(&real))) {
            return "this folder";
        }
    }
    "this chat"
}

fn rows(spot: &Spot, commands: &[Command], data: &Path) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut add = |name, value: &str, holds: &str, then: (&'static str, &'static str)| {
        // A Work session of another program has not all of them.
        if commands.iter().any(|command| command.name == then.0) {
            let value = [value, holds].into_iter().filter(|words| !words.is_empty()).collect::<Vec<_>>().join(" · ");
            rows.push(Row { name, value, then });
        }
    };
    let known = |value: &Option<String>, none: &str| value.clone().filter(|value| !value.is_empty()).unwrap_or_else(|| none.into());
    let order = spot.surface == Surface::Home;
    #[cfg(feature = "full")]
    let order = order || matches!(spot.of, super::eva::Of::Work { native: true, .. });
    let model = match &spot.gauges.model {
        Some(model) if !model.is_empty() && model != models::NONE => model.clone(),
        _ if order => "Eva's order".into(),
        _ if spot.surface == Surface::Work => "the program's own".into(),
        _ => "none yet".into(),
    };
    add("Model", &model, holds(spot.surface), ("model", ""));
    add("Thinking", &known(&spot.gauges.effort, "the model's own"), holds(spot.surface), ("effort", ""));
    if !matches!(spot.modes, Modes::None(_)) {
        let asks = asks_now(spot, data);
        add("What Eva asks", &asks, asks_holds(spot, &asks, data), ("mode", ""));
    }
    #[cfg(feature = "full")]
    if let Some(eva) = spot.eva.as_ref().filter(|_| matches!(spot.surface, Surface::Home | Surface::Chat)) {
        let menu = call(eva.as_ref(), "GET", MENU, None).unwrap_or_default();
        let now = &menu["current"]["chat"];
        let name = of_menu(&menu).into_iter().find(|one| now["account"] == one.account.as_str() && now["model"] == one.id.as_str()).map(|one| one.name);
        let name = name.or_else(|| now["label"].as_str().filter(|name| !name.is_empty()).map(str::to_string));
        add("Model of new chats", &name.unwrap_or_else(|| "what Eva takes by herself".into()), "every window, for good", ("settings", "new-chats"));
    }
    add("How much Eva may do", eva_worklevel::current_level(data).title(), "this whole computer", ("level", ""));
    let search = web_search_cmd::shown(data).map(|(search, _)| search.value).unwrap_or_else(|_| "not readable".into());
    add("Web search", &search, SEARCHES, ("settings", "web"));
    add("Accounts and keys", "", "every chat", ("login", ""));
    add("Plugins", "", match spot.surface {
        Surface::Local => "what is here, and what is missing",
        Surface::Chat => "which apps this chat may use",
        _ => "the apps of this session",
    }, ("plugins", ""));
    let theme = Wishes::here().get("theme").to_string();
    add("How Eva looks", &format!("theme {theme}"), "every terminal here", ("settings", "look"));
    add("All others", "", "what eva settings knows", ("settings", "all"));
    rows
}

/// The list, with this row chosen. `Then::Back` when the person left it.
pub(crate) fn list<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, commands: &[Command], at: usize) -> io::Result<Then> {
    let rows = rows(spot, commands, &eva_data_dir());
    let items = rows.iter().map(|row| Item::new(row.name, row.value.clone())).collect();
    let Some(chosen) = screen.pick("What should be different?", Picker::new(items, at.min(rows.len() - 1)), false)?.made() else { return Ok(Then::Back) };
    let (name, rest) = rows[chosen[0]].then;
    Ok(Then::Row(chosen[0], name.into(), rest.into()))
}

/// `Then::Back` when the person left a list without doing anything.
pub(super) fn run<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot, commands: &[Command], wanted: &str) -> io::Result<Then> {
    let done = match wanted {
        "" => return list(screen, spot, commands, 0),
        "look" => look::settings(screen)?,
        "web" => return web(screen, spot.surface, &eva_data_dir()),
        "accounts" => return Ok(Then::Run("login".into(), String::new())),
        #[cfg(feature = "full")]
        "new-chats" => return new_chats(screen, spot),
        "all" => all(screen)?,
        _ => {
            screen.say("Type /settings, or a part of it behind it: web, accounts, look or all.", Paint::dim)?;
            true
        }
    };
    Ok(if done { Then::Stay } else { Then::Back })
}

#[cfg(feature = "full")]
const MENU: &str = "/api/local/model-menu";

#[cfg(feature = "full")]
/// A model that Eva offers for new chats.
struct Offered {
    account: String,
    id: String,
    name: String,
    place: String,
    levels: Vec<String>,
}

#[cfg(feature = "full")]
fn of_menu(menu: &Value) -> Vec<Offered> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let rows = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut all = Vec::new();
    for account in rows(&menu["accounts"]) {
        for model in rows(&account["models"]) {
            let id = text(&model["id"]);
            let name = [text(&model["name"]), text(&model["model"]), id.clone()].into_iter().find(|name| !name.is_empty());
            let Some(name) = name.filter(|_| !id.is_empty()) else { continue };
            let levels: Vec<String> = rows(&model["efforts"]).iter().map(text).filter(|level| !level.is_empty() && level != models::OWN).collect();
            let levels = if levels.is_empty() { levels } else { std::iter::once(models::OWN.to_string()).chain(levels).collect() };
            all.push(Offered { account: text(&account["id"]), id, name, place: text(&account["name"]), levels });
        }
    }
    all
}

#[cfg(feature = "full")]
/// The model that every new chat starts with, also in the web app and after this window is closed.
/// `/model` is for this chat and this window.
fn new_chats<K: Keys, W: Write>(screen: &mut Screen<K, W>, spot: &Spot) -> io::Result<Then> {
    let Some(eva) = &spot.eva else {
        screen.say("The running Eva keeps this, and she does not answer now. /model chooses the model here.", Paint::dim)?;
        return Ok(Then::Stay);
    };
    if !person::only(screen, person::changes_eva)? {
        return Ok(Then::Stay);
    }
    let menu = match call(eva.as_ref(), "GET", MENU, None) {
        Ok(menu) => menu,
        Err(why) => return screen.say(&why, Paint::bad).map(|()| Then::Stay),
    };
    let (all, now) = (of_menu(&menu), &menu["current"]["chat"]);
    let mut table = Table {
        title: "New chats start with which model?".into(),
        at: all.iter().position(|one| now["account"] == one.account.as_str() && now["model"] == one.id.as_str()).unwrap_or(0),
        rows: all.iter().map(|one| TableRow { levels: one.levels.clone(), ..TableRow::new(&[&one.name, &one.place]) }).collect(),
        between: Some(2),
        keys: "Enter takes it · Left Right thinking · Esc closes".into(),
        empty: "No model is there yet. Accounts and keys adds one.".into(),
        ..Table::default()
    };
    let Choice::Made(Took::Row(row, level)) = screen.table(&mut table, |_| {})? else { return Ok(Then::Back) };
    let one = &all[row];
    let effort = one.levels.get(level).filter(|level| *level != models::OWN).cloned().unwrap_or_default();
    let body = json!({ "action": "default", "place": "chat", "account": one.account, "model": one.id, "effort": effort });
    match call(eva.as_ref(), "POST", MENU, Some(&body)) {
        Ok(_) => screen.say(&format!("New chats start with {} now, in every window.", one.name), Paint::dim)?,
        Err(why) => screen.say(&why, Paint::bad)?,
    }
    Ok(Then::Stay)
}

fn web<K: Keys, W: Write>(screen: &mut Screen<K, W>, surface: Surface, data: &Path) -> io::Result<Then> {
    const USES: [(&str, &str); 3] = [
        ("auto", "your own service first, then the free ones"),
        ("own", "only a service that you set up"),
        ("off", "Eva does not search the web"),
    ];
    if !person::only(screen, person::changes_eva)? {
        return Ok(Then::Stay);
    }
    let now = web_search_cmd::shown(data).map(|(search, _)| search.value).unwrap_or_default();
    // One source that was put first with `eva settings` stays a row, so that it is not lost here.
    let mut uses = USES.map(|(name, about)| (name.to_string(), about)).to_vec();
    if !now.is_empty() && !uses.iter().any(|(name, _)| *name == now) {
        uses.push((now.clone(), "this source first, then the others"));
    }
    let at = uses.iter().position(|(name, _)| *name == now).unwrap_or(0);
    let items = uses.iter().map(|(name, about)| Item::new(name, *about)).collect();
    let Some(chosen) = screen.pick("Where may Eva search the web?", Picker::new(items, at), false)?.made() else { return Ok(Then::Back) };
    match web_search_cmd::change(data, web_search_cmd::SEARCH, Some(&uses[chosen[0]].0)) {
        Ok(now) => screen.say(&format!("Web search is {now} · {SEARCHES}."), Paint::dim)?,
        Err(why) => return screen.say(&why, Paint::bad).map(|()| Then::Stay),
    }
    // A chat in a folder made its tools at the start.
    Ok(if surface == Surface::Local { Then::Run("reload".into(), String::new()) } else { Then::Stay })
}

/// The names of `eva settings` that no other row has.
fn all<K: Keys, W: Write>(screen: &mut Screen<K, W>) -> io::Result<bool> {
    if !person::only(screen, person::changes_eva)? {
        return Ok(true);
    }
    let rows = match settings_cmd::shown() {
        Ok(rows) => others(rows),
        Err(why) => return screen.say(&why, Paint::bad).map(|()| true),
    };
    let items = rows.iter().map(|(name, value, _)| Item::new(name, format!("{value} · {}", settings_cmd::about(name).0))).collect();
    let Some(chosen) = screen.pick("Which setting?", Picker::new(items, 0), false)?.made() else { return Ok(false) };
    let (name, value, _) = &rows[chosen[0]];
    let (about, values) = settings_cmd::about(name);
    let new = if values.is_empty() {
        let Choice::Made(new) = screen.ask_line(&format!("{name}: {about}. Now {value}. A new value, or default:"), false)? else { return Ok(false) };
        new
    } else {
        // Every one of them can go back to what Eva would take.
        let mut values = values;
        values.retain(|value| *value != "default");
        values.push("default");
        let at = values.iter().position(|one| one == value).unwrap_or(values.len() - 1);
        let items = values.iter().map(|value| Item::new(*value, if *value == "default" { "what Eva takes without a choice" } else { "" })).collect();
        let Some(chosen) = screen.pick(&format!("{name}: {about}"), Picker::new(items, at), false)?.made() else { return Ok(false) };
        values[chosen[0]].to_string()
    };
    let new = new.trim();
    if new.is_empty() {
        return Ok(false);
    }
    match settings_cmd::change(name, Some(new).filter(|new| *new != "default")) {
        Ok(now) => screen.say(&format!("{name} is {now} from the next start of Eva."), Paint::dim)?,
        Err(why) => screen.say(&why, Paint::bad)?,
    }
    Ok(true)
}

fn others(rows: Vec<(String, String, ValueSource)>) -> Vec<(String, String, ValueSource)> {
    let has_a_row = |name: &str| name == web_search_cmd::SEARCH || name.starts_with("terminal.") || name.starts_with("full_access.");
    rows.into_iter().filter(|(name, ..)| !has_a_row(name)).collect()
}

#[cfg(all(test, feature = "full"))]
mod tests {
    use super::super::commands_for;
    use super::super::eva::Of;
    use super::super::shared::Asks;
    use super::*;
    use eva_approvals::Mode;
    use eva_tui::testing::{press, Reader};
    use eva_tui::{History, KeyCode};
    use eva_turns::gauges::Gauges;

    fn spot(surface: Surface, data: &Path) -> Spot {
        Spot {
            surface,
            eva: None,
            of: Of::Nothing,
            session: None,
            folder: None,
            asks: Asks::Nobody,
            modes: Modes::Sent(Default::default(), Mode::Smart),
            gauges: Gauges { model: Some("Demo 32B".into()), effort: Some("high".into()), ..Gauges::default() },
            plan: Vec::new(),
            page: String::new(),
            history: History::for_folder(data, "demo"),
        }
    }

    #[test]
    fn every_row_says_its_value_and_where_it_holds_and_opens_a_command_of_that_place() {
        let data = tempfile::tempdir().unwrap();
        for surface in [Surface::Home, Surface::Chat, Surface::Local, Surface::Work] {
            let commands = commands_for(surface);
            let rows = rows(&spot(surface, data.path()), &commands, data.path());
            let value = |name: &str| rows.iter().find(|row| row.name == name).map(|row| row.value.as_str());
            assert_eq!(value("Model"), Some(format!("Demo 32B · {}", holds(surface)).as_str()));
            assert_eq!(value("Web search"), Some("auto · here, new chats and the running Eva"));
            assert!(["Accounts and keys", "How much Eva may do", "How Eva looks", "All others"].iter().all(|name| value(name).is_some()));
            let asks = value("What Eva asks").map(|value| value.rsplit(" · ").next().unwrap_or_default());
            assert!(asks.is_none_or(|holds| holds == if surface == Surface::Work { "this session" } else { "this chat" }), "{asks:?}");
            assert_eq!(value("Thinking").is_some(), surface != Surface::Home, "the overview has no /effort");
            for row in &rows {
                assert!(commands.iter().any(|command| command.name == row.then.0), "{} does nothing in {surface:?}", row.name);
                assert!(!row.value.is_empty(), "{}", row.name);
            }
        }
        let empty = Spot { gauges: Gauges { model: Some(models::NONE.into()), ..Gauges::default() }, ..spot(Surface::Local, data.path()) };
        assert_eq!(rows(&empty, &commands_for(Surface::Local), data.path())[0].value, format!("none yet · {}", holds(Surface::Local)));
        // A place where nothing can be chosen has no row for it.
        let fixed = Spot { modes: Modes::None(""), ..spot(Surface::Local, data.path()) };
        assert!(!rows(&fixed, &commands_for(Surface::Local), data.path()).iter().any(|row| row.name == "What Eva asks"));
    }

    #[test]
    fn enter_goes_on_with_the_command_of_the_row_and_esc_goes_back() {
        let data = tempfile::tempdir().unwrap();
        let (here, commands) = (spot(Surface::Local, data.path()), commands_for(Surface::Local));
        let (mut screen, _) = Reader::sit((100, 30), vec![("What should be different?", vec![press(KeyCode::Down), press(KeyCode::Enter)])]);
        assert!(matches!(run(&mut screen, &here, &commands, "").unwrap(), Then::Row(1, name, rest) if name == "effort" && rest.is_empty()));
        let (mut screen, _) = Reader::sit((100, 30), vec![("What should be different?", vec![press(KeyCode::Esc)])]);
        assert!(matches!(run(&mut screen, &here, &commands, "").unwrap(), Then::Back));
        let (mut screen, paper) = Reader::sit((100, 30), vec![]);
        assert!(matches!(run(&mut screen, &here, &commands, "colour").unwrap(), Then::Stay));
        assert!(paper.text().contains("web, accounts, look or all"));
    }

    #[test]
    fn what_eva_asks_names_what_was_allowed_for_the_chat() {
        let data = tempfile::tempdir().unwrap();
        let proj = data.path().join("demo-repo");
        std::fs::create_dir_all(&proj).unwrap();
        let proj = proj.canonicalize().unwrap();
        let write_args = json!({"path": "a.txt", "content": "hi"});
        let write_step = eva_approvals::judge_call("write_file", &write_args, &proj);
        let folder_grant = eva_approvals::scoped_grant("write_file", &write_args, &write_step, &proj, &[]).unwrap();
        let app_args = json!({"program": "open", "args": ["-a", "Calculator"]});
        let app_step = eva_approvals::judge_call("run_command", &app_args, &proj);
        let app_grant = eva_approvals::scoped_grant("run_command", &app_args, &app_step, &proj, &[]).unwrap();

        let (send, _events) = std::sync::mpsc::channel();
        let asking = std::sync::Arc::new(crate::asking_off::LocalAsking::new(data.path().to_path_buf(), send, (false, false)));
        asking.start_with(Some(crate::harness_cmd::AskArg::Everything));
        let here = Spot { asks: Asks::Local(asking.clone()), modes: Modes::Local(asking.clone()), ..spot(Surface::Local, data.path()) };
        let row = || rows(&here, &commands_for(Surface::Local), data.path()).iter().find(|row| row.name == "What Eva asks").unwrap().value.clone();
        assert_eq!(row(), "Ask for everything · this chat");

        asking.allow_scoped(folder_grant.clone());
        assert_eq!(row(), format!("{} · this chat", asking.now().words), "the same words as below the input");
        assert!(row().contains(&folder_grant.label()) && row().starts_with("Ask for everything · "), "{}", row());

        asking.allow_scoped(app_grant);
        assert_eq!(row(), "Ask for everything · 2 chat grants · this chat");

        asking.ask_again();
        assert_eq!(row(), "Ask for everything · this chat");

        // Explicit --allow files still reports Files allowed in settings.
        let (send_explicit, _events) = std::sync::mpsc::channel();
        let explicit = std::sync::Arc::new(crate::asking_off::LocalAsking::new(data.path().to_path_buf(), send_explicit, (true, false)));
        explicit.start_with(Some(crate::harness_cmd::AskArg::Everything));
        let explicit_spot = Spot { asks: Asks::Local(explicit.clone()), modes: Modes::Local(explicit), ..spot(Surface::Local, data.path()) };
        let explicit_row = rows(&explicit_spot, &commands_for(Surface::Local), data.path()).iter().find(|row| row.name == "What Eva asks").unwrap().value.clone();
        assert_eq!(explicit_row, "Files allowed · this chat");
    }

    #[test]
    fn what_eva_asks_names_the_true_place_for_full_access() {
        let data = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        eva_worklevel::set(data.path(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let (send, _events) = std::sync::mpsc::channel();
        let asking = std::sync::Arc::new(crate::asking_off::LocalAsking::new(data.path().to_path_buf(), send, (false, false)));
        asking.give_full_access();
        let here = Spot {
            folder: Some(project.path().to_path_buf()),
            asks: Asks::Local(asking.clone()),
            modes: Modes::Local(asking.clone()),
            ..spot(Surface::Local, data.path())
        };
        let row = || rows(&here, &commands_for(Surface::Local), data.path()).iter().find(|row| row.name == "What Eva asks").unwrap().value.clone();
        assert_eq!(row(), "Full access · this chat");

        let folder_str = project.path().to_string_lossy().into_owned();
        let write_standing = |toml_rows: &str, note: Value| {
            std::fs::write(data.path().join("settings.toml"), format!("[full_access]\n{toml_rows}")).unwrap();
            std::fs::write(data.path().join("full-access.json"), note.to_string()).unwrap();
        };
        write_standing(
            &format!("understood = true\nfolders = [{}]\n", serde_json::to_string(&folder_str).unwrap()),
            json!({ "understood": true, "always": false, "folders": [folder_str] }),
        );
        assert_eq!(row(), "Full access · this folder");

        write_standing(
            "understood = true\nalways = true\n",
            json!({ "understood": true, "always": true, "folders": [] }),
        );
        assert_eq!(row(), "Full access · every folder");

        asking.set_mode(Mode::Smart);
        assert_eq!(row(), "Smart · this chat");
    }

    #[test]
    fn the_list_comes_back_at_the_row_that_was_changed() {
        let data = tempfile::tempdir().unwrap();
        let (here, commands) = (spot(Surface::Local, data.path()), commands_for(Surface::Local));
        let (mut screen, _) = Reader::sit((100, 30), vec![("What should be different?", vec![press(KeyCode::Enter)])]);
        assert!(matches!(list(&mut screen, &here, &commands, 1).unwrap(), Then::Row(1, name, _) if name == "effort"));
        // The row can be gone by then.
        let (mut screen, _) = Reader::sit((100, 30), vec![("What should be different?", vec![press(KeyCode::Enter)])]);
        assert!(matches!(list(&mut screen, &here, &commands, 99).unwrap(), Then::Row(..)));
    }

    #[test]
    fn the_other_settings_leave_out_what_has_a_row_or_belongs_to_a_person_alone() {
        let row = |name: &str| (name.to_string(), String::new(), ValueSource::Default);
        let left = others(["web.search", "terminal.theme", "full_access.always", "web.reader_url", "vertex.project"].map(row).to_vec());
        assert_eq!(left.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(), ["web.reader_url", "vertex.project"]);
        // Everything that is listed says what it does.
        let all = others(settings_cmd::KNOWN_SETTING_NAMES.iter().copied().map(row).collect());
        assert!(all.len() > 10 && all.iter().all(|(name, ..)| settings_cmd::about(name).0.len() > 10), "{all:?}");
        assert!(settings_cmd::about("model.provider").1 == ["local", "vertex", "chatgpt"]);
    }

    /// Eva with one Google key and one own server, that keeps what was asked of her.
    struct MenuEva(std::sync::Mutex<Vec<Value>>);
    impl crate::chat::api::ChatApi for MenuEva {
        fn base_url(&self) -> String {
            "http://127.0.0.1:4310".into()
        }
        fn send(&self, method: &str, path: &str, _: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), crate::chat::api::Refusal> {
            assert_eq!(path, MENU);
            if method == "POST" {
                self.0.lock().unwrap().push(body.cloned().unwrap_or_default());
            }
            Ok((200, json!({
                "accounts": [
                    { "id": "lanes", "name": "This computer", "models": [{ "id": "home", "name": "Demo 32B", "efforts": [] }] },
                    { "id": "google", "name": "Vertex AI, API key", "models": [{ "id": "gemini-4-neon", "name": "Gemini Neon", "efforts": ["low", "high"] }] },
                ],
                "current": { "chat": { "account": "lanes", "model": "home", "effort": "" } },
            })))
        }
        fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<crate::chat::api::Stream, crate::chat::api::Refusal> {
            unreachable!()
        }
    }

    #[test]
    fn the_model_of_new_chats_is_chosen_for_good_in_the_overview_and_in_a_chat() {
        let data = tempfile::tempdir().unwrap();
        let eva = std::sync::Arc::new(MenuEva(Default::default()));
        for surface in [Surface::Home, Surface::Chat] {
            let here = Spot { eva: Some(eva.clone()), ..spot(surface, data.path()) };
            let commands = commands_for(surface);
            let shown = rows(&here, &commands, data.path());
            let row = shown.iter().find(|row| row.name == "Model of new chats").expect("the row");
            assert_eq!((row.value.as_str(), row.then), ("Demo 32B · every window, for good", ("settings", "new-chats")));
            let keys = vec![press(KeyCode::Down), press(KeyCode::Right), press(KeyCode::Right), press(KeyCode::Enter)];
            let (mut screen, paper) = Reader::sit((110, 30), vec![("New chats start with which model?", keys)]);
            assert!(matches!(run(&mut screen, &here, &commands, "new-chats").unwrap(), Then::Stay));
            assert!(paper.text().contains("New chats start with Gemini Neon now, in every window."), "{}", paper.text());
            let asked = eva.0.lock().unwrap().pop().expect("a change");
            assert_eq!(asked, json!({ "action": "default", "place": "chat", "account": "google", "model": "gemini-4-neon", "effort": "high" }));
        }
        let here = spot(Surface::Local, data.path());
        assert!(!rows(&here, &commands_for(Surface::Local), data.path()).iter().any(|row| row.name == "Model of new chats"));
    }
}
