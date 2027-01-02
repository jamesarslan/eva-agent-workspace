//! What answers a new chat, and which models take over when it cannot.
//!
//! The model that new chats start with is a lane of the settings file, a model of a saved account, or
//! another program. The order the owner keeps ([`crate::model_order`]) names the models after it. The
//! lanes of the file stand in through the order itself. This module adds the models of accounts: they
//! live in the database, and an API account answers through a relay that is open for one message.
//!
//! A message goes to another provider only when the owner chose that. A model of an account is in the
//! order because the owner added it, and a default that is a model of an account has no stand-in
//! until the owner switches that on. A model picked for one chat never has one.
use crate::{
    agent_profiles::lent, config::{ChatEngine, EvaConfig, LaneChoice}, db::EvaDb, local, model_connections::Bridge, AppState,
};
use eva_router::{Lane, LaneKind, ModelPurpose};

/// The model of new chats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum First {
    /// The first lane in the order that is ready.
    Order,
    /// A model of a saved account, by its name in the order.
    Account(String),
    /// Another program, which asks its own models.
    Program,
}

pub(crate) fn first(cfg: &EvaConfig, db: &EvaDb) -> First {
    if !matches!(cfg.effective_chat_engine(), ChatEngine::Harness | ChatEngine::Classic) {
        return First::Program;
    }
    match local::checked_provider_default(db, "eva") {
        Ok(Some(rec)) => return First::Account(rec.connection_id()),
        // The account is gone or lost its key. It is still the choice.
        Err(_) => return First::Account(local::chosen_provider_default(db, "eva").unwrap_or_default()),
        Ok(None) => {}
    }
    local::native_lane_default(db).map_or(First::Order, First::Account)
}

/// Whether the next model answers when `first` cannot.
pub(crate) fn takes_over(first: &First, choice: Option<&LaneChoice>, lanes: &[Lane]) -> bool {
    let chosen = choice.and_then(|c| c.takes_over);
    match first {
        First::Order => chosen.unwrap_or_else(|| {
            // A local default is not permission to send a conversation to
            // a service, subscription or command-line agent. An all-local
            // order still works without asking.
            let local = |l: &Lane| crate::model_catalog::address_place(l.kind.service_url()).is_local();
            let mut answerers = lanes.iter().filter(|l| l.enabled && l.matches_purpose(ModelPurpose::Reasoning));
            !answerers.next().is_some_and(local) || answerers.all(local)
                && !choice.is_some_and(|c| c.order.iter().any(|id| {
                    !c.off.contains(id) && !lanes.iter().any(|l| &l.id == id)
                }))
        }),
        First::Account(_) => chosen == Some(true),
        First::Program => false,
    }
}

/// The model of a saved account with this name, whether or not it can answer now. The lane of an API
/// account holds no key: only a relay can ask it.
pub(crate) fn account_lane(cfg: &EvaConfig, db: &EvaDb, id: &str) -> Option<Lane> {
    if let Some(rec) = local::shareable_providers(db).into_iter().find(|p| p.connection_id() == id) {
        let model = rec.model.rsplit('/').next().unwrap_or(&rec.model);
        return Some(Lane {
            id: id.to_owned(),
            label: if rec.label.contains(model) { rec.label.clone() } else { format!("{} · {model}", rec.label) },
            enabled: rec.enabled && rec.supported() && rec.key_present(),
            kind: LaneKind::OpenAi {
                base_url: rec.api_base(),
                model: rec.model.clone(),
                api_key: String::new(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        });
    }
    crate::vertex_accounts::choices(cfg, db).into_iter().find(|l| l.id == id).or_else(|| lent::lane(cfg, db, id).ok())
}

/// The models of accounts that these names stand for. Names of lanes in the settings file are none.
pub(crate) fn added<'a>(cfg: &EvaConfig, db: &EvaDb, names: impl IntoIterator<Item = &'a String>) -> Vec<Lane> {
    let file = cfg.file_lanes();
    let mut found: Vec<Lane> = Vec::new();
    for id in names {
        if !file.iter().chain(&found).any(|l| &l.id == id) {
            found.extend(account_lane(cfg, db, id));
        }
    }
    found
}

/// The message that is about to be answered, for the question whether another model may answer it.
#[derive(Clone, Copy)]
pub(crate) struct Asked<'a> {
    pub(crate) dot_id: &'a str,
    pub(crate) selector: Option<&'a str>,
}

impl Asked<'_> {
    /// Whether other models answer this message when its account cannot. This asks no provider.
    pub(crate) fn covered(&self, st: &AppState, engine: ChatEngine, profile: &str) -> bool {
        let Some(choice) = st.cfg.lane_choice.get() else { return false };
        let first = first(&st.cfg, &st.db);
        engine == ChatEngine::Harness
            && matches!(first, First::Account(_))
            && takes_over(&first, Some(&choice), &[])
            && on_default(&first, Some(profile), self.selector)
            && !has_own_model(&st.db, self.dot_id)
            && own_lanes(&st.cfg, &st.db).into_iter().chain(others(&st.cfg, &st.db, &first, &choice))
                .any(|l| l.matches_purpose(ModelPurpose::Reasoning))
    }
}

/// The models of accounts in the order that can take over now.
fn others(cfg: &EvaConfig, db: &EvaDb, first: &First, choice: &LaneChoice) -> Vec<Lane> {
    let mut lanes = added(cfg, db, &choice.order);
    lanes.retain(|l| l.enabled && !choice.off.contains(&l.id) && !matches!(first, First::Account(id) if *id == l.id));
    lanes
}

/// The models of the settings file that can take over from an account.
fn own_lanes(cfg: &EvaConfig, db: &EvaDb) -> Vec<Lane> {
    let saved = local::shareable_providers(db);
    let mut lanes = cfg.ready_lanes();
    lanes.retain(|l| l.enabled && !matches!(l.kind, LaneKind::Cli { .. }) && !saved.iter().any(|p| p.id == l.id));
    lanes
}

/// The models of accounts that take over in one message.
pub(crate) struct StandIns {
    /// The lane that must be the one asked first.
    first: First,
    order: Vec<String>,
    lanes: Vec<Lane>,
    // Open for as long as the message is answered.
    relays: Vec<Bridge>,
}

/// The stand-ins of a message that goes to the default model. `None` when it names a model itself,
/// or when the lanes of the settings file already are everything that takes over.
pub(crate) async fn prepare(
    st: &AppState, dot_id: &str, engine: ChatEngine, profile: Option<&str>, selector: Option<&str>,
) -> Option<StandIns> {
    if !matches!(engine, ChatEngine::Harness | ChatEngine::Classic) {
        return None;
    }
    let choice = st.cfg.lane_choice.get()?;
    let first = first(&st.cfg, &st.db);
    if !on_default(&first, profile, selector) || has_own_model(&st.db, dot_id) {
        return None;
    }
    let file = if first == First::Order && choice.takes_over.is_none() {
        st.cfg.effective_lanes()
    } else {
        Vec::new()
    };
    if !takes_over(&first, Some(&choice), &file) {
        return None;
    }
    let mut lanes = Vec::new();
    let mut relays = Vec::new();
    for lane in others(&st.cfg, &st.db, &first, &choice) {
        if !matches!(lane.kind, LaneKind::OpenAi { .. }) {
            lanes.push(lane);
        } else if let Some(manager) = st.work_sessions.as_ref() {
            // One account that cannot answer now does not stop the message.
            if let Ok(relay) = Bridge::native_alternate(manager.accounts.clone(), &lane.id).await {
                lanes.push(local::bridge_lane(&relay));
                relays.push(relay);
            }
        }
    }
    if first != First::Order {
        lanes.extend(own_lanes(&st.cfg, &st.db));
    }
    (!lanes.is_empty()).then_some(StandIns { first, order: choice.order, lanes, relays })
}

/// Whether the message goes to the model of new chats. Another level of thinking does not change that.
fn on_default(first: &First, profile: Option<&str>, selector: Option<&str>) -> bool {
    let selector = selector.unwrap_or_default().trim();
    let unnamed = selector.is_empty() || selector == "default" || selector.starts_with("thinking:");
    let profile = profile.filter(|p| !p.is_empty() && *p != "default");
    match (first, profile) {
        (First::Order, profile) => profile.is_none() && unnamed,
        (First::Account(id), None) => unnamed || selector.strip_prefix("lane:").is_some_and(|name| same(id, name)),
        (First::Account(id), Some(profile)) if lent::names_sign_in(profile) => {
            lent::target(profile, selector).is_ok_and(|(lane, _)| lane == *id)
        }
        (First::Account(id), Some(profile)) => profile == id && unnamed,
        (First::Program, _) => false,
    }
}

/// `name` is `id`, with or without a level behind it.
fn same(id: &str, name: &str) -> bool {
    name.strip_prefix(id).is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// An agent with a model of its own has backups of its own too, or none.
fn has_own_model(db: &EvaDb, dot_id: &str) -> bool {
    crate::agent_spaces::load(db, dot_id).ok().flatten().is_some_and(|p| p.has_own_model())
}

impl StandIns {
    /// Put the stand-ins behind the model that is asked first, in the owner's order. They answer alone
    /// when its account cannot. A chat in a protected project stays with the models it had.
    pub(crate) fn join(&self, lanes: &mut Vec<Lane>, purpose: ModelPurpose, sandbox: bool) -> bool {
        let Some(at) = lanes.iter().position(|l| {
            l.enabled && l.matches_purpose(purpose) && !matches!(l.kind, LaneKind::Cli { .. })
        }) else {
            let absent = lanes.is_empty() && !sandbox && matches!(self.first, First::Account(_));
            if absent {
                *lanes = self.ordered(self.lanes.clone());
            }
            return absent;
        };
        if sandbox || matches!(&self.first, First::Account(id) if *id != lanes[at].id) {
            return false;
        }
        let asked = lanes.remove(at);
        let mut rest: Vec<Lane> = std::mem::take(lanes);
        rest.extend(self.lanes.iter().filter(|l| l.id != asked.id).cloned().map(|mut l| {
            l.read_only |= asked.read_only;
            l
        }));
        lanes.push(asked);
        lanes.extend(self.ordered(rest));
        true
    }

    /// What went wrong with the relay of this account.
    pub(crate) fn reason(&self, id: &str) -> Option<&'static str> {
        self.relays.iter().find(|relay| relay.id() == id)?.reason()
    }

    /// The name of the account that is asked first.
    pub(crate) fn account(&self) -> Option<&str> {
        match &self.first {
            First::Account(id) => Some(id),
            _ => None,
        }
    }

    fn ordered(&self, mut rest: Vec<Lane>) -> Vec<Lane> {
        let mut lanes = Vec::new();
        for id in &self.order {
            if let Some(at) = rest.iter().position(|l| &l.id == id) {
                lanes.push(rest.remove(at));
            }
        }
        lanes.append(&mut rest);
        lanes
    }
}

/// Without takeover only the first model of the order is asked. Lanes that never answer a chat, such
/// as one for small tool calls, stay.
pub(crate) fn only_first(lanes: &mut Vec<Lane>) {
    let mut found = false;
    lanes.retain(|l| {
        let answers = l.enabled && l.matches_purpose(ModelPurpose::Reasoning);
        !answers || !std::mem::replace(&mut found, true)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(id: &str) -> Lane {
        Lane {
            id: id.into(),
            label: id.into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: "https://example.com/v1".into(), model: id.into(), api_key: String::new(), service: String::new(),
            },
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        }
    }

    fn ids(lanes: &[Lane]) -> Vec<&str> {
        lanes.iter().map(|l| l.id.as_str()).collect()
    }

    fn stand_ins(first: First, order: &[&str], lanes: &[&str]) -> StandIns {
        StandIns {
            first,
            order: order.iter().map(|s| s.to_string()).collect(),
            lanes: lanes.iter().map(|id| lane(id)).collect(),
            relays: Vec::new(),
        }
    }

    #[test]
    fn stand_ins_follow_the_order_behind_the_model_that_is_asked_first() {
        let added = stand_ins(First::Order, &["cloud", "shared:demo", "local"], &["shared:demo"]);
        let mut lanes = vec![lane("cloud"), lane("local")];
        assert!(added.join(&mut lanes, ModelPurpose::Reasoning, false));
        assert_eq!(ids(&lanes), ["cloud", "shared:demo", "local"]);

        // The first lane that is on stays the first one asked, as the Models page says.
        let mut lanes = vec![Lane { enabled: false, ..lane("cloud") }, lane("local")];
        assert!(added.join(&mut lanes, ModelPurpose::Reasoning, false));
        assert_eq!(ids(&lanes), ["local", "cloud", "shared:demo"]);

        // What the first model may not do, its stand-in may not do either.
        let mut lanes = vec![Lane { read_only: true, ..lane("cloud") }];
        assert!(added.join(&mut lanes, ModelPurpose::Reasoning, false));
        assert!(lanes[1].read_only);

        let mut lanes = vec![lane("cloud"), lane("local")];
        assert!(!added.join(&mut lanes, ModelPurpose::Reasoning, true), "a protected project keeps its models");
        assert_eq!(ids(&lanes), ["cloud", "local"]);
    }

    #[test]
    fn stand_ins_of_an_account_join_only_that_account() {
        let added = stand_ins(First::Account("shared:demo".into()), &["local", "shared:demo"], &["cloud", "local"]);
        let mut lanes = vec![lane("shared:demo")];
        assert!(added.join(&mut lanes, ModelPurpose::Reasoning, false));
        assert_eq!(ids(&lanes), ["shared:demo", "local", "cloud"]);
        let mut lanes = vec![lane("shared:other")];
        assert!(!added.join(&mut lanes, ModelPurpose::Reasoning, false));
        assert_eq!(ids(&lanes), ["shared:other"]);
    }

    #[test]
    fn only_a_message_to_the_default_model_has_stand_ins() {
        let order = First::Order;
        assert!(on_default(&order, None, None) && on_default(&order, Some("default"), Some("thinking:high")));
        assert!(!on_default(&order, None, Some("lane:cloud")), "a model picked for this chat");
        assert!(!on_default(&order, Some("shared:demo"), None));
        let api = First::Account("shared:demo".into());
        assert!(on_default(&api, Some("shared:demo"), None) && on_default(&api, None, None));
        assert!(!on_default(&api, Some("shared:other"), None) && !on_default(&api, None, Some("lane:cloud")));
        let plan = First::Account("codex/gpt-6".into());
        assert!(on_default(&plan, Some("codex"), Some("gpt-6:high")) && on_default(&plan, None, Some("lane:codex/gpt-6")));
        assert!(!on_default(&plan, Some("codex"), Some("gpt-5.6")) && !on_default(&plan, None, Some("lane:codex/gpt-6-mini")));
        assert!(!on_default(&First::Program, None, None));
    }

    #[test]
    fn an_account_has_no_stand_in_until_the_owner_says_so() {
        let said = |takes_over| Some(LaneChoice { takes_over, ..Default::default() });
        let account = First::Account("shared:demo".into());
        assert!(!takes_over(&account, None, &[]) && !takes_over(&account, said(None).as_ref(), &[]));
        assert!(takes_over(&account, said(Some(true)).as_ref(), &[]));
        assert!(takes_over(&First::Order, None, &[]) && !takes_over(&First::Order, said(Some(false)).as_ref(), &[]));
        assert!(!takes_over(&First::Program, said(Some(true)).as_ref(), &[]));
    }

    #[test]
    fn without_takeover_only_one_lane_answers_and_small_jobs_keep_theirs() {
        let quick = Lane { purposes: vec![ModelPurpose::FastTool], ..lane("quick") };
        let mut lanes = vec![Lane { enabled: false, ..lane("off") }, lane("cloud"), quick, lane("local")];
        only_first(&mut lanes);
        assert_eq!(ids(&lanes), ["off", "cloud", "quick"]);
    }
}
