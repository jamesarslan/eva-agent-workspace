//! The "/" commands of a chat with the running Eva, and the lists they choose from.

use super::{show_earlier, EvaSide};
use crate::chat::api::{encode, text, Refusal};
use crate::chat::talk::{self, agents, engine_name, find_agent, Agent, Line, Models, Route, Talk};
use crate::chat::commands::shared::{export, Then};
use crate::chat::commands::{eva, person};
use crate::chat::{first_row, show_facts};
use crate::front::chats as front_chats;
use crate::front::models as front_models;
use crate::{eva_data_dir, work_cmd, ConfiguredLane};
use std::path::PathBuf;
use eva_tui::{Choice, Item, Keys, Message, Paint, Picker, Row, Screen, Table, Took};
use serde_json::{json, Value};
use std::io::{self, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) struct Deleted {
    agent: Agent,
    thread: String,
    path: String,
    until: Instant,
}

impl EvaSide {
    /// Run a "/" command.
    pub(super) fn act<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<Then> {
        match name {
            "retry" => return self.retry(screen),
            "background" => return Ok(Then::Leave),
            "delete" => return self.delete(screen, rest),
            _ => self.change(screen, name, rest)?,
        }
        Ok(Then::Stay)
    }

    fn change<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<()> {
        match name {
            "new" => {
                self.begin(self.talk.agent.clone());
                screen.say(&self.new_chat(), Paint::dim)
            }
            "agents" => self.choose_agent(screen, rest),
            "rewind" => self.rewind(screen),
            "fork" => self.fork(screen),
            "export" => match self.talk.refresh() {
                Ok(lines) => {
                    let said: Vec<_> = lines.into_iter().map(|line| (line.mine, line.text)).collect();
                    export(screen, Some(&self.folder), &self.talk.title(), rest, &said)
                }
                Err(e) => screen.say(&e.message, Paint::bad),
            },
            "resume" => self.resume(screen),
            "model" => self.choose_model(screen, rest),
            "effort" => self.choose_effort(screen, rest),
            "plugins" => self.choose_plugins(screen),
            "status" => self.status(screen),
            _ => Ok(()),
        }
    }

    fn choose_agent<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, wanted: &str) -> io::Result<()> {
        let list = match agents(self.talk.api.as_ref()) {
            Ok(list) => list,
            Err(e) => return screen.say(&e.message, Paint::bad),
        };
        let agent = if wanted.is_empty() {
            let Some(agent) = pick_agent(screen, &list, &self.talk.agent.id)? else { return Ok(()) };
            agent
        } else {
            match find_agent(&list, wanted) {
                Ok(agent) => agent.clone(),
                Err(msg) => return screen.say(&msg, Paint::bad),
            }
        };
        self.begin(agent);
        screen.say(&format!("{} {}", self.new_chat(), self.files()), Paint::dim)
    }

    /// Start over with an empty chat, and with the model the person chose.
    fn begin(&mut self, agent: Agent) {
        self.talk.start(agent);
        if let Some(route) = &self.chosen {
            self.talk.choose(route.clone());
        }
    }

    fn new_chat(&self) -> String {
        let model = self.chosen.as_ref().map(|route| format!(", using {}", self.talk.models.label(route)));
        format!("New chat with {}{}.", self.talk.agent.name, model.unwrap_or_default())
    }

    fn resume<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let api = Arc::clone(&self.talk.api);
        let entries = front_chats::load_all(&eva_data_dir(), Some(api.as_ref()));
        if entries.is_empty() {
            return screen.say("There are no earlier conversations.", Paint::dim);
        }
        let items = front_chats::items(&entries);
        let Some(chosen) = screen.pick("Go on with which conversation?", Picker::new(items, 0), false)?.made() else { return Ok(()) };
        match entries[chosen[0]].clone() {
            front_chats::Entry::Chat { agent: agent_id, id, .. } => {
                let list = match agents(api.as_ref()) {
                    Ok(list) => list,
                    Err(e) => return screen.say(&e.message, Paint::bad),
                };
                let Some(agent) = list.into_iter().find(|a| a.id == agent_id) else { return Ok(()) };
                match self.talk.open(agent, &id) {
                    Ok(lines) => {
                        screen.say(&format!("{} with {}\n", self.talk.title(), self.talk.agent.name), Paint::bold)?;
                        show_earlier(screen, lines)
                    }
                    Err(e) => screen.say(&e.message, Paint::bad),
                }
            }
            front_chats::Entry::Work { work, .. } if !work.of_terminal() => {
                match work_cmd::connect_work_api() {
                    Ok(work_api) => {
                        work_cmd::attach::open(screen, &self.history, work_api, &work.id)?;
                        screen.say("Back in the conversation from before.", Paint::dim)?;
                    }
                    Err(_) => screen.say(&format!("Open this Work session with: eva work attach {}", work.id), Paint::dim)?,
                }
                self.show_facts(screen);
                Ok(())
            }
            front_chats::Entry::Work { work, folder, .. } => {
                front_chats::open_local(screen, &self.history, &work.id, folder)?;
                screen.say("Back in the conversation from before.", Paint::dim)?;
                self.show_facts(screen);
                Ok(())
            }
            front_chats::Entry::Local(chat) => {
                let folder = chat.workspace.map(PathBuf::from);
                front_chats::open_local(screen, &self.history, &chat.id, folder)?;
                screen.say("Back in the conversation from before.", Paint::dim)?;
                self.show_facts(screen);
                Ok(())
            }
        }
    }

    fn choose_model<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, wanted: &str) -> io::Result<()> {
        match Models::load(self.talk.api.as_ref()) {
            Ok(models) => self.talk.models = models,
            Err(e) => return screen.say(&e.message, Paint::bad),
        }
        let mut models = self.talk.models.clone();
        models.add_more(self.talk.api.as_ref());
        if let Some(base) = requested_nitro_base(wanted) {
            models.add_nitro_base(self.talk.api.as_ref(), base);
        }
        let models = &models;
        let route = if wanted.is_empty() {
            let Some(route) = pick_model(screen, models, &self.talk.route)? else { return Ok(()) };
            route
        } else {
            match by_words(screen, models, &self.talk.route, wanted)? {
                Ok(Some(route)) => route,
                Ok(None) => return Ok(()),
                Err(msg) => return screen.say(&msg, Paint::bad),
            }
        };
        let picked_nitro = models.is_nitro(&route);
        let route = match models.reach(self.talk.api.as_ref(), &route) {
            Ok(None) => route,
            Ok(Some(route)) => {
                // Now it is one of those that are set up, with its name.
                if let Ok(models) = Models::load(self.talk.api.as_ref()) {
                    self.talk.models = models;
                }
                route
            }
            Err(why) => return screen.say(&why.message, Paint::bad),
        };
        self.use_model_with_note(screen, route, picked_nitro)
    }

    fn use_model<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, route: Route) -> io::Result<()> {
        self.use_model_with_note(screen, route, false)
    }

    fn use_model_with_note<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, route: Route, picked_nitro: bool) -> io::Result<()> {
        let nitro = picked_nitro || self.talk.models.is_nitro(&route);
        self.chosen = Some(route.clone());
        self.talk.choose(route);
        screen.say(&format!("Now using {}.", describe(&self.talk)), Paint::dim)?;
        if nitro {
            screen.say(talk::NITRO_WARNING, Paint::dim)?;
        }
        Ok(())
    }

    fn choose_effort<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, wanted: &str) -> io::Result<()> {
        let mut level = wanted.to_string();
        if level.is_empty() {
            let levels = levels(&self.talk);
            if levels.is_empty() {
                return screen.say("This model has no effort setting here.", Paint::dim);
            }
            let now = levels.iter().position(|l| *l == self.talk.models.level(&self.talk.route)).unwrap_or(0);
            let local = self.talk.models.answering(&self.talk.route).is_some_and(|(m, _)| m.category == "local");
            let items = effort_items(&levels, local);
            let Some(chosen) = screen.pick("How long should the model think?", Picker::new(items, now), false)?.made() else { return Ok(()) };
            level.clone_from(&levels[chosen[0]]);
        }
        match with_effort(&self.talk, &level) {
            Ok(route) => self.use_model(screen, route),
            Err(msg) => screen.say(&msg, Paint::bad),
        }
    }

    fn choose_plugins<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        if self.talk.route.engine != "harness" {
            let by = engine_name(&self.talk.route.engine);
            return screen.say(&format!("{by} brings its own tools. Choose which of Eva's apps it may use in the web app: {}/#/plugins", self.talk.api.base_url()), Paint::dim);
        }
        let apps = match apps(&self.talk) {
            Ok(apps) => apps,
            Err(e) => return screen.say(&e.message, Paint::bad),
        };
        if apps.is_empty() {
            return screen.say(&format!("{} has no apps, tools or skills to choose from. Connect some at {}/#/plugins", self.talk.agent.name, self.talk.api.base_url()), Paint::dim);
        }
        let limit = self.talk.plugins.as_ref();
        let marked: Vec<usize> = (0..apps.len()).filter(|i| limit.is_none_or(|l| apps[*i].allowed_by(l))).collect();
        let items = apps.iter().map(|a| Item::new(&a.label, &a.detail)).collect();
        let picker = Picker::new(items, 0).many(&marked);
        let Some(chosen) = screen.pick("What may this chat use? Eva still asks before it changes something.", picker, false)?.made() else { return Ok(()) };
        if chosen.len() == apps.len() {
            // Without a limit there is nothing to restore.
            let limited = self.talk.plugins.is_some();
            self.talk.limit(limited.then(|| json!("restore_defaults")));
            return screen.say("This chat may use everything this agent has.", Paint::dim);
        }
        let ids = |group: &str| -> Vec<&str> {
            chosen.iter().map(|i| &apps[*i]).filter(|a| a.group == group).map(|a| a.id.as_str()).collect()
        };
        let limit = json!({
            "native": { "accounts": ids("accounts"), "servers": ids("servers"), "skills": ids("skills") }
        });
        self.talk.limit(Some(limit));
        screen.say(&format!("From the next message on, this chat uses {} of {}.", chosen.len(), apps.len()), Paint::dim)
    }

    fn status<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let talk = &self.talk;
        let title = talk.title();
        let chat = match (&talk.thread, title.as_str()) {
            (None, _) => "new".to_string(),
            (Some(id), "") => id.clone(),
            (Some(id), title) => format!("{title} ({id})"),
        };
        let limit = if talk.plugins.is_some() { "limited, see /plugins" } else { "everything this agent has" };
        show_facts(screen, &[
            ("Agent", talk.agent.name.clone()),
            ("Chat", chat),
            ("Model", describe(talk)),
            ("Apps", limit.to_string()),
            ("Files", self.files()),
            ("Web app", talk.api.base_url().to_string()),
        ])
    }

    /// The chat as it is saved now. Without one there is nothing to go back to.
    fn lines<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<Option<Vec<Line>>> {
        match self.talk.refresh() {
            Ok(lines) if lines.is_empty() => screen.say("Nothing was said here yet.", Paint::dim)?,
            Ok(lines) => return Ok(Some(lines)),
            Err(e) => screen.say(&e.message, Paint::bad)?,
        }
        Ok(None)
    }

    /// Go on in a new chat that ends before this message.
    fn before(&mut self, lines: &[Line], at: usize) -> Result<(), String> {
        match at.checked_sub(1).map(|last| lines[last].id) {
            Some(last) => self.talk.branch(last).map_err(|e| e.message)?,
            None => {
                let (agent, route, project) = (self.talk.agent.clone(), self.talk.route.clone(), self.talk.project.clone());
                self.talk.start(agent);
                self.talk.choose(route);
                self.talk.project = project;
            }
        }
        self.looked = None;
        Ok(())
    }

    fn rewind<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let Some(lines) = self.lines(screen)? else { return Ok(()) };
        let mine: Vec<usize> = (0..lines.len()).filter(|at| lines[*at].mine).collect();
        let items = mine.iter().map(|at| Item::new(first_row(&lines[*at].text), "")).collect();
        let picker = Picker::new(items, mine.len().saturating_sub(1));
        let Some(chosen) = screen.pick("Go back to before which message? This chat stays as it is.", picker, false)?.made() else { return Ok(()) };
        let at = mine[chosen[0]];
        if let Err(why) = self.before(&lines, at) {
            return screen.say(&why, Paint::bad);
        }
        screen.editor().replace(&lines[at].text);
        screen.say("This is a new chat up to there, and your message is in the line. The files stay as they are now.", Paint::dim)
    }

    fn retry<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<Then> {
        let Some(lines) = self.lines(screen)? else { return Ok(Then::Stay) };
        let Some(at) = lines.iter().rposition(|line| line.mine) else { return Ok(Then::Stay) };
        if let Err(why) = self.before(&lines, at) {
            screen.say(&why, Paint::bad)?;
            return Ok(Then::Stay);
        }
        screen.say("Once more, in a new chat. The one from before stays as it is.", Paint::dim)?;
        let mut message = Message::sent(&lines[at].text);
        message.plain = true;
        Ok(Then::Say(message))
    }

    fn fork<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let Some(lines) = self.lines(screen)? else { return Ok(()) };
        match self.before(&lines, lines.len()) {
            Ok(()) => screen.say("This is a copy now. /resume opens the chat from before.", Paint::dim),
            Err(why) => screen.say(&why, Paint::bad),
        }
    }

    fn delete<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, rest: &str) -> io::Result<Then> {
        let rest = rest.trim();
        if rest.eq_ignore_ascii_case("undo") {
            let Some(deleted) = self.deleted.take() else {
                screen.say("There is no deleted chat to bring back.", Paint::dim)?;
                return Ok(Then::Stay);
            };
            if Instant::now() > deleted.until {
                screen.say("The time to bring that chat back has passed.", Paint::dim)?;
                return Ok(Then::Stay);
            }
            if let Err(why) = eva::call(self.talk.api.as_ref(), "POST", &format!("{}/restore", deleted.path), None) {
                screen.say(&why, Paint::bad)?;
                return Ok(Then::Stay);
            }
            match self.talk.open(deleted.agent, &deleted.thread) {
                Ok(_) => {
                    self.news_at = Some((Instant::now(), self.talk.thread.clone()));
                    screen.say("The chat is back.", Paint::dim)?;
                }
                Err(why) => screen.say(&why.message, Paint::bad)?,
            }
            return Ok(Then::Stay);
        }
        if !rest.is_empty() {
            screen.say("Type /delete to put this chat away, or /delete undo to bring the last one back.", Paint::dim)?;
            return Ok(Then::Stay);
        }
        let Some(thread) = self.talk.thread.clone() else {
            screen.say("Nothing was said here yet.", Paint::dim)?;
            return Ok(Then::Stay);
        };
        if !person::only(screen, person::changes_eva)? {
            return Ok(Then::Stay);
        }
        let path = format!("/api/dots/{}/threads/{}", encode(&self.talk.agent.id), encode(&thread));
        let deleted = match eva::call(self.talk.api.as_ref(), "DELETE", &path, None) {
            Ok(deleted) => deleted,
            Err(why) => {
                screen.say(&why, Paint::bad)?;
                return Ok(Then::Stay);
            }
        };
        let seconds = deleted["undo_seconds"].as_u64().unwrap_or(60);
        self.deleted = (seconds > 0).then(|| Deleted {
            agent: self.talk.agent.clone(),
            thread,
            path,
            until: Instant::now() + Duration::from_secs(seconds),
        });
        self.begin(self.talk.agent.clone());
        let line = if seconds > 0 {
            format!("Deleted. /delete undo brings it back within {seconds} seconds.")
        } else {
            "Deleted.".into()
        };
        screen.say(&line, Paint::dim)?;
        Ok(Then::Stay)
    }
}

pub(crate) fn pick_agent<K: Keys, W: Write>(screen: &mut Screen<K, W>, list: &[Agent], now: &str) -> io::Result<Option<Agent>> {
    let on: Vec<&Agent> = list.iter().filter(|a| a.enabled).collect();
    let items = on.iter().map(|a| Item::new(&a.name, &a.role)).collect();
    let start = on.iter().position(|a| a.id == now).unwrap_or(0);
    let chosen = screen.pick("Talk to whom?", Picker::new(items, start), false)?.made();
    Ok(chosen.map(|i| on[i[0]].clone()))
}

fn service_url(provider: &str) -> Option<&'static str> {
    match provider {
        "openrouter" => Some("https://openrouter.ai/api/v1"),
        "openai" => Some("https://api.openai.com/v1"),
        "anthropic" => Some("https://api.anthropic.com/v1"),
        _ => None,
    }
}

/// Build the rows of `/model` in a chat using `front::models`'s `Offer` and `Row` builders, with
/// "Eva's order" on top, where each model runs, "free" or its price when known, and "in use".
fn model_offers(models: &Models, now: &Route, lanes: &[ConfiguredLane]) -> (Vec<front_models::Offer>, usize) {
    let automatic = Route { engine: "harness".into(), ..Route::default() };
    let ordered = now.engine == "harness" && now.model.is_empty() && now.profile.is_empty();
    let first = models.label(&automatic);
    let mut top = front_models::Offer::default();
    top.chosen.name = "Eva's order".into();
    top.place = format!("{first} first");
    top.note = if ordered { "in use".into() } else { "tries the next when needed".into() };
    let mut offers = vec![top];
    let current = (!ordered).then(|| models.find(now)).flatten();
    let mut at = 0;
    for (idx, m) in models.list.iter().enumerate() {
        let configured = m.route.model.strip_prefix("lane:").and_then(|id| front_models::of_selector(lanes, id));
        let mut offer = match configured {
            Some(mut offer) => {
                if !m.label.is_empty() {
                    offer.chosen.name = m.label.clone();
                }
                offer
            }
            None => {
                let place = if m.category == "local" {
                    "this computer".into()
                } else if m.provider == "google-vertex" {
                    "Vertex AI".into()
                } else if m.provider == "codex" || m.route.engine == "codex" {
                    "through Codex".into()
                } else if !m.provider_label.is_empty() {
                    if m.route.engine == "omp" && !m.provider_label.contains("OMP") {
                        format!("{} · OMP", m.provider_label)
                    } else {
                        m.provider_label.clone()
                    }
                } else {
                    m.detail.clone()
                };
                let price = if m.free_only || m.category == "local" {
                    "free".into()
                } else if m.category == "subscription" {
                    "your plan".into()
                } else {
                    String::new()
                };
                let mut offer = front_models::Offer::default();
                offer.chosen = front_models::Chosen { name: m.label.clone(), model: m.model_id.clone(), effort: m.default_level.clone(), ..Default::default() };
                offer.place = place;
                offer.price = price;
                if m.category == "subscription" && !m.model_id.is_empty() {
                    if let Some(p) = eva_turns::prices::lookup_price(None, &m.model_id) {
                        offer.detail = format!("your plan · worth {}", p.per_million_words());
                    }
                } else if offer.price.is_empty() && !m.model_id.is_empty() {
                    if let Some(url) = service_url(&m.provider) {
                        offer = offer.facts(&front_models::server_lane(url, &m.model_id));
                    } else if let Some(p) = eva_turns::prices::lookup_price(None, &m.model_id) {
                        offer.price = format!(
                            "{} in, {} out",
                            eva_turns::prices::dollar_rate(p.input),
                            eva_turns::prices::dollar_rate(p.output)
                        );
                    }
                }
                offer
            }
        };
        offer.levels = if m.levels.is_empty() {
            Vec::new()
        } else {
            let mut levels: Vec<String> = std::iter::once(front_models::OWN).chain(m.levels.iter().map(String::as_str)).map(str::to_string).collect();
            levels.dedup();
            levels
        };
        if !m.ready {
            offer.blocked = "not ready".into();
        }
        let is_nitro = m.provider == "openrouter" && talk::is_nitro_model_id(&m.model_id);
        if is_nitro {
            offer.price = "may cost more".into();
            offer.detail = talk::NITRO_WARNING.into();
        }
        offer.rare = m.more.is_some();
        let canonical = if is_nitro { talk::openrouter_model_id(&m.model_id) } else { "" };
        offer.also = [m.provider_label.as_str(), m.detail.as_str(), m.model_id.as_str(), canonical].join(" ");
        if let Some((active, level)) = current {
            if active == m {
                offer.note = "in use".into();
                if let Some(level) = level {
                    offer.chosen.effort = level.to_string();
                }
                at = idx + 1;
            }
        }
        offers.push(offer);
    }
    (offers, at)
}

pub(crate) fn pick_model<K: Keys, W: Write>(screen: &mut Screen<K, W>, models: &Models, now: &Route) -> io::Result<Option<Route>> {
    pick_model_matching(screen, models, now, "")
}

fn requested_nitro_base(wanted: &str) -> Option<&str> {
    let trimmed = wanted.strip_suffix(front_models::SHOW).unwrap_or(wanted).trim();
    talk::nitro_base(trimmed)
        .or_else(|| front_models::with_level(trimmed).and_then(|(name, _)| talk::nitro_base(name)))
}

fn nitro_offers(models: &Models, base: &str) -> Vec<(front_models::Offer, Route)> {
    let mut out = Vec::new();
    for nb in models.nitro_matches(base) {
        let full = format!("{}{}", nb.base_id, talk::NITRO_SUFFIX);
        // Never duplicate an already-saved :nitro row for the same account.
        if models.list.iter().any(|m| {
            m.provider == "openrouter"
                && talk::openrouter_model_id(&m.model_id).eq_ignore_ascii_case(&full)
                && (m.route.profile == nb.account
                    || (!m.account_id.is_empty()
                        && nb.account.strip_prefix("shared:") == Some(m.account_id.as_str())))
        }) {
            continue;
        }
        let place = if nb.account_label.is_empty() { "OpenRouter".to_string() } else { nb.account_label.clone() };
        let mut offer = front_models::Offer::default();
        offer.chosen = front_models::Chosen { name: full.clone(), model: full.clone(), ..Default::default() };
        offer.place = place;
        offer.price = "may cost more".into();
        offer.detail = talk::NITRO_WARNING.into();
        offer.levels = if nb.levels.is_empty() {
            Vec::new()
        } else {
            let mut levels: Vec<String> = std::iter::once(front_models::OWN)
                .chain(nb.levels.iter().map(String::as_str))
                .map(str::to_string)
                .collect();
            levels.dedup();
            levels
        };
        offer.also = format!("{} {full}", offer.place);
        out.push((offer, Route { engine: "harness".into(), profile: nb.account.clone(), model: full }));
    }
    out
}

pub(crate) fn pick_model_matching<K: Keys, W: Write>(screen: &mut Screen<K, W>, models: &Models, now: &Route, find: &str) -> io::Result<Option<Route>> {
    let automatic = Route { engine: "harness".into(), ..Route::default() };
    let lanes = front_models::lanes(&eva_data_dir());
    let (mut offers, at) = model_offers(models, now, &lanes);
    let mut routes: Vec<Route> = models.list.iter().map(|m| m.route.clone()).collect();
    let mut defaults: Vec<String> = models.list.iter().map(|m| m.default_level.clone()).collect();
    if let Some(base) = requested_nitro_base(find) {
        for (offer, route) in nitro_offers(models, base) {
            offers.push(offer);
            routes.push(route);
            defaults.push(String::new());
        }
    }
    let rows: Vec<Row> = offers.iter().map(front_models::Offer::row).collect();
    let mut table = Table {
        title: "Choose a model".into(),
        rows,
        between: Some(2),
        gives_way: vec![4, 3, 5],
        keys: front_models::keys(&offers),
        empty: "No model is ready.".into(),
        at,
        find: find.into(),
        ..Table::default()
    };
    match screen.table(&mut table, |_| {})? {
        Choice::Made(Took::Row(0, _)) => Ok(Some(automatic)),
        Choice::Made(Took::Row(row, level)) => {
            let mut route = routes[row - 1].clone();
            if let Some(lv) = offers[row].levels.get(level) {
                let default = &defaults[row - 1];
                if lv != front_models::OWN && !route.model.is_empty() && lv != default {
                    route.model = format!("{}:{lv}", route.model);
                }
            }
            Ok(Some(route))
        }
        _ => Ok(None),
    }
}

/// The model that these words name. When they fit several, the list shows those.
pub(crate) fn by_words<K: Keys, W: Write>(screen: &mut Screen<K, W>, models: &Models, now: &Route, wanted: &str) -> io::Result<Result<Option<Route>, String>> {
    if let Some(words) = wanted.strip_suffix(front_models::SHOW) {
        return pick_model_matching(screen, models, now, words).map(Ok);
    }
    let why = match pick_by_name(models, wanted) {
        Ok(route) => return Ok(Ok(Some(route))),
        Err(why) => why,
    };
    if !fits_several(models, wanted) {
        return Ok(Err(why));
    }
    pick_model_matching(screen, models, now, wanted).map(Ok)
}

pub(crate) fn fits_several(models: &Models, wanted: &str) -> bool {
    let name = front_models::with_level(wanted).map_or(wanted, |(name, _)| name);
    if let Some(base) = talk::nitro_base(name) {
        return models.nitro_matches(base).len() > 1;
    }
    with_words(models, &name.to_lowercase()).len() > 1
}

/// The ready models that have these words. One that an account only has besides counts when no
/// other one has them.
fn with_words<'a>(models: &'a Models, words: &str) -> Vec<&'a talk::Model> {
    let hits: Vec<&talk::Model> = models.list.iter().filter(|model| model.ready && has_words(model, words)).collect();
    let common: Vec<&talk::Model> = hits.iter().copied().filter(|model| model.more.is_none()).collect();
    if common.is_empty() { hits } else { common }
}

fn has_words(model: &talk::Model, words: &str) -> bool {
    let text = format!("{} {} {} {} {} {}", model.label, model.route.model, model.model_id, model.provider_label, model.detail, engine_name(&model.route.engine)).to_lowercase();
    words.split_whitespace().all(|word| text.contains(word))
}

/// The model a person named: its exact selector or name first, then the only one whose name and
/// place contain all typed words. When the same model stands under both Eva and another engine,
/// Eva's own wins unless the other engine is named.
///
/// A level can stand behind the name, as in `carbon high`.
pub(crate) fn pick_by_name(models: &Models, wanted: &str) -> Result<Route, String> {
    let whole = by_name(models, wanted);
    let Some((name, level)) = front_models::with_level(wanted).filter(|_| whole.is_err()) else { return whole };
    let Ok(mut route) = by_name(models, name) else { return whole };
    let levels = models
        .list
        .iter()
        .find(|m| m.route == route)
        .map(|m| m.levels.clone())
        .or_else(|| models.nitro_for(&route).map(|nb| nb.levels.clone()))
        .unwrap_or_default();
    if level != front_models::OWN {
        if !levels.iter().any(|one| one == level) {
            let has = if levels.is_empty() { "has no levels here".into() } else { format!("knows these levels: {}", levels.join(", ")) };
            return Err(format!("This model {has}."));
        }
        route.model = if route.model.is_empty() {
            format!("thinking:{level}")
        } else {
            format!("{}:{level}", route.model)
        };
    }
    Ok(route)
}

fn by_name(models: &Models, wanted: &str) -> Result<Route, String> {
    let wanted = wanted.trim();
    let ready = || models.list.iter().filter(|m| m.ready);
    let exact_id = |m: &&talk::Model| {
        !wanted.is_empty()
            && (m.route.model.eq_ignore_ascii_case(wanted)
                || m.route.model.strip_prefix("lane:").is_some_and(|id| id.eq_ignore_ascii_case(wanted))
                || (!m.route.profile.is_empty() && m.route.profile.eq_ignore_ascii_case(wanted)))
    };
    if let Some(m) = ready().find(exact_id) {
        return Ok(m.route.clone());
    }
    let exact_model: Vec<&talk::Model> = ready()
        .filter(|m| {
            !wanted.is_empty()
                && !m.model_id.is_empty()
                && (m.model_id.eq_ignore_ascii_case(wanted)
                    || (m.provider == "openrouter"
                        && talk::openrouter_model_id(&m.model_id).eq_ignore_ascii_case(wanted)))
        })
        .collect();
    let exact_common: Vec<&talk::Model> = exact_model.iter().copied().filter(|m| m.more.is_none()).collect();
    let exact_hits = if exact_common.is_empty() { exact_model } else { exact_common };
    if let Some(result) = choose_one(wanted, &exact_hits) {
        return result;
    }
    if let Some(base) = talk::nitro_base(wanted) {
        let hits = models.nitro_matches(base);
        return match hits.as_slice() {
            [one] => Ok(Route {
                engine: "harness".into(),
                profile: one.account.clone(),
                model: format!("{}{}", one.base_id, talk::NITRO_SUFFIX),
            }),
            [] => Err(format!("No paid OpenRouter model called \"{wanted}\" is ready. /model lists available models.")),
            many => {
                let names: Vec<String> = many
                    .iter()
                    .take(6)
                    .map(|nb| {
                        let who = if nb.account_label.is_empty() { nb.account.as_str() } else { nb.account_label.as_str() };
                        format!("{}{} ({who})", nb.base_id, talk::NITRO_SUFFIX)
                    })
                    .collect();
                Err(format!("\"{wanted}\" fits more than one model: {}. Type more of the name.", names.join(", ")))
            }
        };
    }
    let exact_label: Vec<&talk::Model> = ready().filter(|m| m.label.eq_ignore_ascii_case(wanted)).collect();
    if let Some(result) = choose_one(wanted, &exact_label) {
        return result;
    }
    let close = with_words(models, &wanted.to_lowercase());
    choose_one(wanted, &close).unwrap_or_else(|| {
        Err(format!("No model called \"{wanted}\" is ready. eva lanes shows Eva's own models, /model lists them all."))
    })
}

fn choose_one(wanted: &str, hits: &[&talk::Model]) -> Option<Result<Route, String>> {
    match hits {
        [] => None,
        [one] => Some(Ok(one.route.clone())),
        many => {
            if many.iter().all(|m| m.label.eq_ignore_ascii_case(&many[0].label)) {
                let own: Vec<&talk::Model> = many.iter().copied().filter(|m| m.route.engine == "harness").collect();
                if let [one] = own.as_slice() {
                    return Some(Ok(one.route.clone()));
                }
            }
            Some(Err(ambiguous(wanted, many)))
        }
    }
}

fn ambiguous(wanted: &str, many: &[&talk::Model]) -> String {
    let shown = &many[..many.len().min(6)];
    let names: Vec<String> = shown
        .iter()
        .map(|m| {
            let collides = shown.iter().filter(|other| other.label.eq_ignore_ascii_case(&m.label)).count() > 1;
            if !collides {
                return m.label.clone();
            }
            let same_engine = shown
                .iter()
                .filter(|other| other.label.eq_ignore_ascii_case(&m.label) && other.route.engine == m.route.engine)
                .count()
                > 1;
            let qualifier = if !same_engine {
                engine_name(&m.route.engine)
            } else if !m.route.model.is_empty() {
                m.route.model.as_str()
            } else if !m.route.profile.is_empty() {
                m.route.profile.as_str()
            } else {
                m.detail.as_str()
            };
            if qualifier.is_empty() { m.label.clone() } else { format!("{} ({qualifier})", m.label) }
        })
        .collect();
    format!("\"{wanted}\" fits more than one model: {}. Type more of the name.", names.join(", "))
}

const LOCAL_XHIGH_NOTE: &str = "One local test solved more tasks in 2.4× the time";

pub(crate) fn effort_items(levels: &[String], local: bool) -> Vec<Item> {
    levels
        .iter()
        .map(|level| Item::new(level, if local && level.as_str() == "xhigh" { LOCAL_XHIGH_NOTE } else { "" }))
        .collect()
}

/// Levels the current model offers.
fn levels(talk: &Talk) -> Vec<String> {
    talk.models.answering(&talk.route).map(|(m, _)| m.levels.clone()).unwrap_or_default()
}

pub(super) fn with_effort(talk: &Talk, level: &str) -> Result<Route, String> {
    let known = levels(talk);
    let Some((model, _)) = talk.models.answering(&talk.route).filter(|_| !known.is_empty()) else {
        return Err("This model has no effort setting here.".into());
    };
    let level = level.trim().to_lowercase();
    if !known.contains(&level) {
        return Err(format!("This model knows these levels: {}.", known.join(", ")));
    }
    let mut route = model.route.clone();
    if level != "default" {
        route.model = if route.model.is_empty() {
            format!("thinking:{level}")
        } else {
            format!("{}:{level}", route.model)
        };
    }
    Ok(route)
}

fn describe(talk: &Talk) -> String {
    let level = talk.models.level(&talk.route);
    let by = match engine_name(&talk.route.engine) {
        "Eva" => String::new(),
        other => format!(" with {other}"),
    };
    let effort = if matches!(level.as_str(), "" | "default") { String::new() } else { format!(", {level} effort") };
    format!("{}{by}{effort}", talk.models.label(&talk.route))
}

/// Something a chat may use: a connected account, a tool server or a skill.
struct App {
    group: &'static str,
    id: String,
    label: String,
    detail: String,
}

impl App {
    fn allowed_by(&self, limit: &Value) -> bool {
        let named = |list: Option<&Value>| {
            list.and_then(Value::as_array).is_some_and(|l| l.iter().any(|v| v.as_str() == Some(&self.id)))
        };
        if limit.is_string() {
            return true;
        }
        match limit.get("native") {
            Some(native) => named(native.get(self.group)),
            // The older kind of limit covers accounts only and leaves out tool servers.
            None => self.group == "skills" || self.group == "accounts" && named(limit.get("accounts")),
        }
    }
}

/// What this agent may use with Eva's own models.
fn apps(talk: &Talk) -> Result<Vec<App>, Refusal> {
    let report = talk.api.get("/api/local/plugins")?;
    let project = talk.project.as_ref().map_or("", |p| p.id.as_str());
    let more = talk.api.get(&format!(
        "/api/local/plugins/native-sources?agent={}&project_id={}", encode(&talk.agent.id), encode(project)
    ))?;
    let rows = |v: &Value, key: &str| v.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let has = |v: &Value, key: &str, wanted: &str| rows(v, key).iter().any(|x| x.as_str() == Some(wanted));
    let yes = |v: &Value, key: &str| v.get(key).and_then(Value::as_bool) == Some(true);
    let agent = rows(&report, "agents").into_iter().find(|a| text(a, "id") == talk.agent.id).unwrap_or(Value::Null);
    let mut apps = Vec::new();
    for plugin in rows(&report, "plugins") {
        for account in rows(&plugin, "accounts") {
            let id = text(&account, "id");
            let usable = text(&plugin, "transport") != "none" && yes(&account, "ready") && !yes(&account, "needs_key")
                && has(&account, "enabled_harnesses", "eva") && has(&agent, "policy_accounts", id);
            if usable {
                let name = [text(&account, "label"), text(&account, "name")].into_iter().find(|n| !n.is_empty());
                apps.push(App { group: "accounts", id: id.into(), label: text(&plugin, "label").into(), detail: name.unwrap_or("").into() });
            }
        }
    }
    for (group, key) in [("servers", "id"), ("skills", "name")] {
        apps.extend(rows(&more, group).iter().map(|row| App {
            group,
            id: text(row, key).into(),
            label: text(row, "name").into(),
            detail: if group == "servers" { "tool server".into() } else { format!("skill · {}", text(row, "description")) },
        }));
    }
    Ok(apps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::api::{ChatApi, Refusal, Stream};
    use eva_tui::testing::{press, Reader};
    use eva_tui::KeyCode;

    struct CatalogEva(Value);
    impl ChatApi for CatalogEva {
        fn base_url(&self) -> String { "http://127.0.0.1:4310".into() }
        fn send(&self, _: &str, path: &str, _: &[(&str, &str)], _: Option<&Value>) -> Result<(u16, Value), Refusal> {
            match path {
                "/api/local/model-connections" => Ok((200, self.0.clone())),
                "/api/local/harness-defaults" => Ok((200, json!({ "chat_engine": "harness" }))),
                other => panic!("unexpected {other}"),
            }
        }
        fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<Stream, Refusal> {
            unreachable!()
        }
    }

    #[test]
    fn chat_model_list_uses_front_models_rows_with_place_price_in_use_and_evas_order() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("eva.toml"),
            "[[lanes]]\nid = \"home-1\"\nlabel = \"Demo 32B\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"demo-32b\"\n",
        )
        .unwrap();
        let lanes = front_models::lanes(dir.path());
        let api = CatalogEva(json!({
            "active_summary": { "chat": { "engine": "harness", "preset": "lane:home-1" } },
            "catalog": [
                { "kind": "lane", "selector": "lane:home-1", "engine": "harness", "category": "local", "provider": "local", "provider_label": "Local", "model": "demo-32b", "model_label": "Demo 32B", "ready": true, "can_use_in_chat": true },
                { "kind": "lane", "selector": "lane:free", "engine": "harness", "category": "federated", "provider": "openrouter", "provider_label": "OpenRouter", "model": "demo/free", "model_label": "Free Cloud", "free_only": true, "ready": true, "can_use_in_chat": true },
                { "kind": "lane", "selector": "lane:off", "engine": "harness", "category": "cloud", "provider": "google-vertex", "provider_label": "Vertex AI", "model": "gemini-demo", "model_label": "Vertex Demo", "ready": false, "can_use_in_chat": true },
            ]
        }));
        let models = Models::load(&api).unwrap();
        let active = Route { engine: "harness".into(), profile: String::new(), model: "lane:home-1".into() };
        let (offers, at) = model_offers(&models, &active, &lanes);
        assert_eq!(at, 1, "active model is selected");
        let rows: Vec<Row> = offers.iter().map(front_models::Offer::row).collect();
        assert_eq!(rows[0].cells[0], "Eva's order");
        assert_eq!(rows[1].cells[0], "Demo 32B");
        assert_eq!(rows[1].cells[1], "this computer");
        assert_eq!(rows[1].cells[3], "free");
        assert_eq!(rows[1].cells[5], "in use");
        assert_eq!(rows[2].cells[1], "OpenRouter");
        assert_eq!(rows[2].cells[3], "free");
        assert_eq!(rows[3].cells[1], "Vertex AI");
        assert_eq!(rows[3].blocked, "not ready");

        // When Eva's order is active, row 0 is selected and marked "in use".
        let ordered = Route { engine: "harness".into(), ..Route::default() };
        let (offers, at) = model_offers(&models, &ordered, &lanes);
        assert_eq!(at, 0);
        assert_eq!(offers[0].note, "in use");

        // Interactive table picks row 0 ("Eva's order") on Enter, and rendered rows show place/price/in use.
        let (mut screen, paper) = Reader::sit((90, 24), vec![("Eva's order", vec![press(KeyCode::Enter)])]);
        let chosen = pick_model(&mut screen, &models, &ordered).unwrap().unwrap();
        assert_eq!(chosen, ordered);
        let drawn = paper.text();
        assert!(drawn.contains("Eva's order") && drawn.contains("OpenRouter") && drawn.contains("free") && drawn.contains("in use"), "{drawn}");
    }

    #[test]
    fn the_gemini_models_of_one_key_look_alike_and_a_chat_names_the_one_that_answers() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("eva.toml"),
            "[[lanes]]\nid = \"gemini\"\nkind = \"vertex\"\nenabled = true\nmodel = \"gemini-4-neon\"\napi_key_env = \"DEMO_GOOGLE_KEY\"\n",
        )
        .unwrap();
        let row = |selector: &str, model: &str| json!({ "kind": "lane", "selector": selector, "engine": "harness", "category": "cloud", "provider": "google-vertex", "provider_label": "Vertex AI", "model": model, "model_label": format!("gemini · {model}"), "default_thinking": "low", "thinking_levels": ["low", "high"], "ready": true, "can_use_in_chat": true });
        let api = |rows: Vec<Value>| CatalogEva(json!({ "active_summary": { "chat": { "engine": "harness", "preset": "lane:gemini" } }, "catalog": rows }));
        let (neon, carbon) = (row("lane:gemini", "gemini-4-neon"), row("lane:gemini/gemini-4-carbon", "gemini-4-carbon"));
        let models = Models::load(&api(vec![neon.clone(), carbon])).unwrap();
        let chosen = |model: &str| Route { engine: "harness".into(), profile: String::new(), model: model.into() };
        let (offers, at) = model_offers(&models, &chosen("lane:gemini/gemini-4-carbon"), &front_models::lanes(dir.path()));
        assert_eq!(offers[1..].iter().map(|offer| offer.place.as_str()).collect::<Vec<_>>(), ["Vertex AI, API key"; 2]);
        assert_eq!(at, 2);
        let lanes = front_models::lanes(dir.path());
        assert!(front_models::of_selector(&lanes, "gemini/another-model").is_none() && front_models::of_selector(&lanes, "other/gemini-4-carbon").is_none());
        assert_eq!(models.label(&chosen("lane:gemini/gemini-4-carbon:high")), "gemini-4-carbon");
        assert_eq!(models.label(&chosen("")), "gemini-4-neon");
        // With one model the name of the sign-in is enough.
        assert_eq!(Models::load(&api(vec![neon])).unwrap().label(&chosen("")), "gemini");
    }

    #[test]
    fn pick_by_name_handles_same_label_across_engines_and_distinguishes_true_ties() {
        let api = CatalogEva(json!({
            "active_summary": { "chat": { "engine": "harness", "preset": "lane:vertex-alpha" } },
            "catalog": [
                { "kind": "lane", "selector": "lane:vertex-alpha", "engine": "harness", "category": "cloud", "provider": "google-vertex", "provider_label": "Vertex AI", "group_label": "Google Vertex AI · Eva Native", "model": "demo-alpha", "model_label": "Demo Alpha", "ready": true, "can_use_in_chat": true },
                { "kind": "omp_model", "selector": "google-vertex/demo-alpha", "engine": "omp", "category": "cloud", "provider": "google-vertex", "provider_label": "Google Vertex", "group_label": "Google Vertex · OMP", "model": "google-vertex/demo-alpha", "model_label": "Demo Alpha", "ready": true, "can_use_in_chat": true },
                { "kind": "lane", "selector": "lane:eu-beta", "engine": "harness", "category": "cloud", "provider": "google-vertex", "provider_label": "Vertex AI", "group_label": "Google Vertex AI · Eva Native", "model": "demo-beta", "model_label": "Demo Beta", "ready": true, "can_use_in_chat": true },
                { "kind": "lane", "selector": "lane:us-beta", "engine": "harness", "category": "cloud", "provider": "google-vertex", "provider_label": "Vertex AI", "group_label": "Google Vertex AI · Eva Native", "model": "demo-beta", "model_label": "Demo Beta", "ready": true, "can_use_in_chat": true },
            ]
        }));
        let models = Models::load(&api).unwrap();
        // Same label on Eva and OMP: partial name chooses Eva's own, while naming OMP chooses OMP.
        let eva = pick_by_name(&models, "alpha").unwrap();
        assert_eq!((eva.engine.as_str(), eva.model.as_str()), ("harness", "lane:vertex-alpha"));
        let omp = pick_by_name(&models, "alpha omp").unwrap();
        assert_eq!((omp.engine.as_str(), omp.model.as_str()), ("omp", "google-vertex/demo-alpha"));
        // Two Eva lanes with the same label: ambiguity message distinguishes them instead of repeating the bare label.
        let err = pick_by_name(&models, "beta").unwrap_err();
        assert!(err.contains("lane:eu-beta") && err.contains("lane:us-beta"), "{err}");
        assert!(!err.contains("Demo Beta, Demo Beta"), "{err}");
        assert_eq!(pick_by_name(&models, "us-beta").unwrap().model, "lane:us-beta");
    }

    #[test]
    fn a_level_behind_the_name_of_a_model_is_taken_too() {
        let api = CatalogEva(json!({
            "active_summary": { "chat": { "engine": "harness", "preset": "lane:gemini" } },
            "catalog": [
                { "kind": "lane", "selector": "lane:gemini", "engine": "harness", "model": "gemini-4-neon", "model_label": "Gemini 4 Neon", "thinking_levels": ["low", "high"], "ready": true, "can_use_in_chat": true },
                { "kind": "lane", "selector": "lane:gemini/gemini-4-carbon", "engine": "harness", "model": "gemini-4-carbon", "model_label": "Gemini 4 Carbon", "thinking_levels": ["low", "high"], "ready": true, "can_use_in_chat": true },
            ]
        }));
        let models = Models::load(&api).unwrap();
        assert_eq!(pick_by_name(&models, "carbon high").unwrap().model, "lane:gemini/gemini-4-carbon:high");
        assert_eq!(pick_by_name(&models, "carbon").unwrap().model, "lane:gemini/gemini-4-carbon");
        assert!(pick_by_name(&models, "carbon max").unwrap_err().contains("low, high"));
        assert!(pick_by_name(&models, "gemini 4 high").is_err(), "two models have that name");
    }

    #[test]
    fn effort_menu_notes_xhigh_for_local_models_only() {
        let levels = ["low", "medium", "high", "xhigh"].map(String::from);
        let local = effort_items(&levels, true);
        assert_eq!(local.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["low", "medium", "high", "xhigh"]);
        assert_eq!(local[..3].iter().map(|i| i.detail.as_str()).collect::<Vec<_>>(), ["", "", ""]);
        assert_eq!(local[3].detail, LOCAL_XHIGH_NOTE);
        assert!(effort_items(&levels, false).iter().all(|i| i.detail.is_empty()));
    }


    struct NitroEva {
        connections: std::sync::Mutex<Value>,
        menu: Value,
        search_menu: Value,
        chosen: std::sync::Mutex<Vec<Value>>,
    }

    impl ChatApi for NitroEva {
        fn base_url(&self) -> String { "http://127.0.0.1:4310".into() }
        fn send(&self, method: &str, path: &str, _: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), Refusal> {
            match (method, path) {
                ("GET", "/api/local/model-connections") => Ok((200, self.connections.lock().unwrap().clone())),
                ("GET", "/api/local/harness-defaults") => Ok((200, json!({ "chat_engine": "harness" }))),
                ("GET", "/api/local/model-menu") => Ok((200, self.menu.clone())),
                ("GET", p) if p.starts_with("/api/local/model-menu?search=") => Ok((200, self.search_menu.clone())),
                ("POST", "/api/local/model-menu") => {
                    let body = body.cloned().unwrap_or_default();
                    self.chosen.lock().unwrap().push(body.clone());
                    let model = body["model"].as_str().unwrap_or_default().to_string();
                    let effort = body["effort"].as_str().unwrap_or_default().to_string();
                    let chat_model = if effort.is_empty() { String::new() } else { format!("thinking:{effort}") };
                    let saved_id = "shared:model-11112222333344445555666677778888";
                    let mut conns = self.connections.lock().unwrap();
                    conns["catalog"].as_array_mut().unwrap().push(json!({
                        "kind": "shared_provider",
                        "selector": saved_id,
                        "connection_id": saved_id,
                        "account_id": "router",
                        "engine": "harness",
                        "category": "federated",
                        "provider": "openrouter",
                        "provider_label": "OpenRouter",
                        "model": format!("openrouter/{model}"),
                        "model_label": format!("Router · {}", model.rsplit('/').next().unwrap_or(&model)),
                        "thinking_levels": ["low", "high"],
                        "default_thinking": "low",
                        "free_only": false,
                        "ready": true,
                        "can_use_in_chat": true
                    }));
                    Ok((200, json!({
                        "ok": true,
                        "route": { "engine": "harness", "profile": saved_id, "model": "" },
                        "chat_model": chat_model
                    })))
                }
                (m, p) => panic!("unexpected {m} {p}"),
            }
        }
        fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<Stream, Refusal> {
            unreachable!()
        }
    }

    #[test]
    fn exact_openrouter_nitro_resolves_preserves_vendor_and_suffix_and_warns_without_duplicating_lists() {
        let api = NitroEva {
            connections: std::sync::Mutex::new(json!({
                "model_connections": [
                    { "id": "shared:router", "chat_agents": ["harness"] },
                    { "id": "shared:model-11112222333344445555666677778888", "chat_agents": ["harness"] },
                ],
                "active_summary": { "chat": { "engine": "harness", "preset": "shared:router" } },
                "catalog": [
                    {
                        "kind": "shared_provider",
                        "selector": "shared:router",
                        "connection_id": "shared:router",
                        "account_id": "router",
                        "engine": "harness",
                        "category": "federated",
                        "provider": "openrouter",
                        "provider_label": "OpenRouter",
                        "model": "openrouter/openrouter/auto",
                        "model_label": "Router · auto",
                        "free_only": false,
                        "ready": true,
                        "can_use_in_chat": true
                    }
                ]
            })),
            // Base model is switched off in the default menu and returned by ?search=<base>.
            menu: json!({
                "accounts": [{
                    "id": "shared:router",
                    "name": "Router",
                    "kind": "openrouter",
                    "kind_label": "OpenRouter key",
                    "engine": "harness",
                    "state": "ready",
                    "can_nitro": true,
                    "models": [
                        { "id": "openrouter/auto", "name": "Auto", "route": { "engine": "harness" } },
                        { "id": "demo/demo-chat-1", "name": "Demo Chat 1", "efforts": ["low", "high"], "route": null }
                    ]
                }]
            }),
            search_menu: json!({
                "accounts": [{
                    "id": "shared:router",
                    "name": "Router",
                    "kind": "openrouter",
                    "kind_label": "OpenRouter key",
                    "engine": "harness",
                    "state": "ready",
                    "can_nitro": true,
                    "models": [
                        { "id": "demo/demo-v4.1-flash-1214", "name": "Demo v4.1 Flash", "efforts": ["low", "high"], "route": null }
                    ]
                }]
            }),
            chosen: std::sync::Mutex::default(),
        };

        // Ordinary list is not duplicated with :nitro variants.
        let mut models = Models::load(&api).unwrap();
        models.add_more(&api);
        let (offers, _) = model_offers(&models, &Route { engine: "harness".into(), ..Route::default() }, &[]);
        assert!(!offers.iter().any(|o| o.chosen.model.contains(":nitro") || o.chosen.name.contains(":nitro")));

        // Switched-off base is fetched on demand for exact :nitro, and preserves vendor + suffix.
        models.add_nitro_base(&api, "demo/demo-v4.1-flash-1214");
        let picked = pick_by_name(&models, "demo/demo-v4.1-flash-1214:nitro").unwrap();
        assert_eq!(picked, Route {
            engine: "harness".into(),
            profile: "shared:router".into(),
            model: "demo/demo-v4.1-flash-1214:nitro".into(),
        });
        assert!(models.is_nitro(&picked));

        // Explicit effort on exact :nitro passes through reach and preserves vendor + suffix.
        let picked_high = pick_by_name(&models, "demo/demo-v4.1-flash-1214:nitro high").unwrap();
        assert_eq!(picked_high.model, "demo/demo-v4.1-flash-1214:nitro:high");
        assert!(pick_by_name(&models, "demo/demo-v4.1-flash-1214:nitro max").unwrap_err().contains("low, high"));

        // Interactive table opened with exact :nitro shows the higher-throughput cost warning.
        let (mut screen, paper) = Reader::sit((100, 24), vec![("may cost more", vec![press(KeyCode::Esc)])]);
        let _ = pick_model_matching(&mut screen, &models, &Route::default(), "demo/demo-v4.1-flash-1214:nitro").unwrap();
        let drawn = paper.text();
        assert!(drawn.contains("may cost more") && drawn.contains("faster providers"), "{drawn}");

        // Reaching saves the exact vendor + :nitro model ID and post-save reload keeps it intact.
        let saved = models.reach(&api, &picked_high).unwrap().unwrap();
        assert_eq!(saved.profile, "shared:model-11112222333344445555666677778888");
        assert_eq!(saved.model, "thinking:high");
        {
            let sent = api.chosen.lock().unwrap();
            assert_eq!(sent[0]["account"], "shared:router");
            assert_eq!(sent[0]["model"], "demo/demo-v4.1-flash-1214:nitro");
            assert_eq!(sent[0]["effort"], "high");
        }

        let reloaded = Models::load(&api).unwrap();
        assert!(reloaded.is_nitro(&saved));
        assert_eq!(reloaded.label(&saved), "demo/demo-v4.1-flash-1214:nitro");
        assert_eq!(reloaded.level(&saved), "high");
        // Saved :nitro model is found directly by exact vendor/model:nitro ID and shows warning in offers.
        let again = pick_by_name(&reloaded, "demo/demo-v4.1-flash-1214:nitro").unwrap();
        assert_eq!(again.profile, saved.profile);
        let (offers_after, _) = model_offers(&reloaded, &saved, &[]);
        let nitro_offer = offers_after.iter().find(|o| o.chosen.model.contains(":nitro")).unwrap();
        assert_eq!(nitro_offer.price, "may cost more");
        assert!(nitro_offer.detail.contains("faster providers") && nitro_offer.detail.contains("cost more"));
    }

    #[test]
    fn openrouter_nitro_rejects_spoofed_free_managed_concatenated_arbitrary_and_non_chat_cases() {
        let api = NitroEva {
            connections: std::sync::Mutex::new(json!({
                "model_connections": [
                    { "id": "shared:proxy", "chat_agents": ["harness"] },
                    { "id": "shared:free", "chat_agents": ["harness"] },
                    { "id": "mc_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "chat_agents": ["harness"] },
                    { "id": "shared:paid", "chat_agents": ["harness"] },
                ],
                "active_summary": { "chat": { "engine": "harness", "preset": "shared:paid" } },
                "catalog": []
            })),
            menu: json!({
                "accounts": [
                    // Spoofed label "OpenRouter" on a non-OpenRouter proxy (can_nitro omitted/false).
                    {
                        "id": "shared:proxy",
                        "name": "OpenRouter",
                        "kind": "api",
                        "kind_label": "OpenAI-compatible key",
                        "engine": "harness",
                        "state": "ready",
                        "models": [{ "id": "demo/proxy-only", "name": "Proxy Only", "route": null }]
                    },
                    // Free-only OpenRouter account (can_nitro false).
                    {
                        "id": "shared:free",
                        "name": "OpenRouter Free",
                        "kind": "openrouter",
                        "kind_label": "OpenRouter, free models",
                        "engine": "harness",
                        "state": "ready",
                        "models": [{ "id": "demo/free-only", "name": "Free Only", "route": null }]
                    },
                    // Managed OpenRouter Free account (can_nitro false).
                    {
                        "id": "mc_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                        "name": "OpenRouter Managed",
                        "kind": "openrouter",
                        "kind_label": "OpenRouter, free models",
                        "engine": "harness",
                        "state": "ready",
                        "models": [{ "id": "openrouter/free", "name": "Free", "route": { "engine": "harness" } }]
                    },
                    // Paid canonical OpenRouter account with valid base, colon-suffixed base, non-chat base, and custom entry.
                    {
                        "id": "shared:paid",
                        "name": "Router Paid",
                        "kind": "openrouter",
                        "kind_label": "OpenRouter key",
                        "engine": "harness",
                        "state": "ready",
                        "can_nitro": true,
                        "models": [
                            { "id": "demo/demo-v4.1-flash-1214", "name": "Demo Flash", "route": null },
                            { "id": "demo/demo-free:free", "name": "Demo Free", "route": null },
                            { "id": "demo/text-embedding-3", "name": "Embed", "route": null },
                            { "id": "demo/custom-typed", "name": "Custom", "custom": true, "route": null },
                            { "id": "openrouter/free", "name": "Free Router", "route": null }
                        ]
                    }
                ]
            }),
            search_menu: json!({ "accounts": [] }),
            chosen: std::sync::Mutex::default(),
        };

        let mut models = Models::load(&api).unwrap();
        models.add_more(&api);

        // Positive: known chat-capable colon-free base on paid canonical OpenRouter account works.
        assert_eq!(
            pick_by_name(&models, "demo/demo-v4.1-flash-1214:nitro").unwrap().profile,
            "shared:paid"
        );

        // Negative cases: all must fail cleanly.
        for rejected in [
            // Non-canonical proxy labeled "OpenRouter"
            "demo/proxy-only:nitro",
            // Free-only OpenRouter account
            "demo/free-only:nitro",
            // Managed / free router
            "openrouter/free:nitro",
            // Unknown base model
            "demo/unknown-model:nitro",
            // Non-chat-capable model
            "demo/text-embedding-3:nitro",
            // Unverified custom model
            "demo/custom-typed:nitro",
            // Concatenated variants
            "demo/demo-v4.1-flash-1214:free:nitro",
            "demo/demo-v4.1-flash-1214:nitro:nitro",
            "demo/demo-v4.1-flash-1214:exacto:nitro",
            "demo/demo-free:free:nitro",
            // Generic / arbitrary suffixes
            "demo/demo-v4.1-flash-1214:floor",
            "demo/demo-v4.1-flash-1214:online",
            "demo/demo-v4.1-flash-1214:exacto",
            "demo/demo-v4.1-flash-1214:custom",
            // Missing vendor
            "demo-v4.1-flash-1214:nitro",
        ] {
            assert!(pick_by_name(&models, rejected).is_err(), "expected rejection for {rejected}");
        }
    }
}
