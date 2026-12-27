//! A connected computer gets names and opaque row keys. Resolution, including any
//! provider or CLI account lookup, happens on the computer that owns the menu.
use super::{choose_row, omp_caps, Account, EvaConfig, EvaDb, Facts, MenuModel, Pick, Route, WorkRoute};
use eva_machines::other_eva::{tidy, work::{models::{self, Choice, Menu}, No}};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

// Scope the row to this daemon. This is a lookup key, never authorization. Reopening
// the picker after a restart obtains fresh keys, even on identically configured peers.
fn key(parts: &[&str]) -> String {
    static INSTANCE: LazyLock<uuid::Uuid> = LazyLock::new(uuid::Uuid::new_v4);
    let mut hash = Sha256::new();
    hash.update(INSTANCE.as_bytes());
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    format!("{:x}", hash.finalize())[..32].to_owned()
}

fn row_key(account: &Account, row: &MenuModel) -> String {
    key(&[&account.id, &account.name, account.engine, &row.id, &row.model, &row.name, &row.detail])
}

fn accounts(cfg: &EvaConfig, db: &EvaDb) -> Result<Vec<Account>, No> {
    let facts = Facts::read(cfg, db, omp_caps(false)).map_err(|_| No::Failed)?;
    let mut accounts = facts.accounts();
    // OMP presets name a configured program choice. Check its primary model just as
    // the local picker does. Never send its config or auxiliary model roles.
    let presets = facts.omp.presets.iter().filter(|p| {
        !p.name.eq_ignore_ascii_case("default") && p.checked_model(&facts.omp.models).is_ok()
    });
    let models = presets.map(|p| MenuModel {
        id: p.name.clone(), name: p.name.clone(), model: p.default_model.clone().unwrap_or_default(),
        default_effort: p.thinking_level.clone().unwrap_or_default(), on: true,
        route: Some(Route {
            engine: "omp".into(), model: p.name.clone(),
            work: WorkRoute { harness: "omp".into(), preset: p.name.clone(), ..Default::default() },
            ..Default::default()
        }),
        ..Default::default()
    }).collect();
    accounts.push(Account {
        id: "omp-presets".into(), name: "OMP presets".into(), engine: "omp", engine_label: "OMP".into(),
        kind: "preset", state: "ready", models, ..Default::default()
    });
    accounts.retain_mut(|a| {
        a.models.retain(|m| m.on && (!m.id.is_empty() || m.route.is_some()));
        a.state == "ready" && !a.models.is_empty()
    });
    Ok(accounts)
}

fn label(db: &EvaDb, text: &str, max: usize) -> String {
    let shown = db.secrets_vault.scrub_output(text);
    if shown.contains("://") || shown.starts_with('/') || shown.contains(":\\") || !crate::evidence_gate::find_secret_spans(&shown).is_empty() {
        return "Private name".into();
    }
    tidy(&shown, max)
}

fn describe(db: &EvaDb, a: &Account) -> models::Account {
    let models = a.models.iter().map(|m| models::Model {
        id: row_key(a, m),
        // Two presets can load the same model with different capacities.
        name: if !m.detail.is_empty() && m.detail != m.id { label(db, &m.detail, 300) } else { label(db, &m.called(), 300) },
        model: label(db, &m.model, 300),
        efforts: m.efforts.clone(), effort: m.effort.clone(), default_effort: m.default_effort.clone(),
        own_effort: m.own_effort, favourite: m.favourite, free: m.free,
        harness: m.route.as_ref().map_or_else(|| "eva".into(), |r| r.work.harness.clone()),
        own_harness: m.own.as_ref().map(|r| r.work.harness.clone()).unwrap_or_default(),
        nitro: a.can_nitro && m.id.ends_with(super::NITRO_SUFFIX),
        context: m.context, tools: m.tools, images: m.images, video: m.video,
    }).collect();
    models::Account {
        id: key(&[&a.id]), name: label(db, &a.name, 120), kind: a.kind.to_owned(),
        engine_label: a.engine_label.to_owned(), local: a.local, models,
    }
}

fn current(st: &crate::AppState, accounts: &[Account], (engine, profile, model): (String, String, String)) -> Option<Choice> {
    // An unnamed Native chat uses its first enabled lane, just as a turn does.
    let implicit = engine == "harness" && profile.is_empty() && (model.is_empty() || model.starts_with("thinking:"));
    let lane = implicit.then(|| crate::local::native_agent_lanes(&st.cfg, &st.db)
        .into_iter().find(crate::work_sessions::native_tool_lane).map(|l| l.id)).flatten();
    let saved = lane.as_deref().and_then(|id| super::unnamed_choice(&st.db, crate::config::ChatEngine::Harness, None, Some(id)));
    for a in accounts {
        for m in &a.models {
            let Some(r) = &m.route else { continue };
            if lane.as_deref().is_some_and(|id| r.work.preset.strip_prefix("lane:") == Some(id)) {
                let used = if model.is_empty() { saved.as_deref().unwrap_or_default() } else { &model };
                let effort = used.strip_prefix("thinking:").filter(|level| m.efforts.iter().any(|e| e == level)).unwrap_or_default();
                return Some(Choice { key: row_key(a, m), effort: effort.into(), reviewed: None });
            }
            if r.engine != engine || r.profile != profile { continue; }
            let levels = std::iter::once("").chain(m.efforts.iter().map(String::as_str));
            for level in levels {
                if super::with_level(&r.model, level) == model {
                    return Some(Choice { key: row_key(a, m), effort: level.into(), reviewed: None });
                }
            }
        }
    }
    None
}

pub(crate) fn menu(st: &crate::AppState, agent: &str, chat: Option<&crate::db::ChatThread>) -> Result<Menu, No> {
    // As in the local menu, ask only the configured keyless servers about effort.
    let places = super::server_effort::places(&st.cfg.effective_lanes(), &super::shareable_providers(&st.db));
    super::server_effort::refresh(places);
    let all = accounts(&st.cfg, &st.db)?;
    let current = crate::chat_route::previous_model(st, agent, chat).and_then(|route| current(st, &all, route));
    let menu = Menu { current, accounts: all.iter().map(|a| describe(&st.db, a)).collect() };
    if !menu.ok() || serde_json::to_vec(&menu).map_err(|_| No::Failed)?.len() + 128 >= eva_machines::other_eva::MAX_ANSWER {
        return Err(No::Failed);
    }
    Ok(menu)
}

fn find<'a>(accounts: &'a [Account], key: &str) -> Result<(&'a Account, &'a MenuModel), No> {
    let mut matches = accounts.iter().flat_map(|a| a.models.iter().map(move |m| (a, m)))
        .filter(|(a, m)| row_key(a, m) == key);
    let found = matches.next().ok_or(No::NoModel)?;
    if matches.next().is_some() { return Err(No::NoModel); }
    Ok(found)
}

pub(crate) fn engine(cfg: &EvaConfig, db: &EvaDb, key: &str) -> Result<crate::config::ChatEngine, No> {
    let all = accounts(cfg, db)?;
    let (account, _) = find(&all, key)?;
    crate::config::ChatEngine::parse(account.engine).ok_or(No::NoModel)
}

pub(crate) fn pick(cfg: &EvaConfig, db: &EvaDb, actor: &str, choice: &Choice, work: Option<&str>) -> Result<Pick, No> {
    let all = accounts(cfg, db)?;
    let (a, m) = find(&all, &choice.key)?;
    if let Some(kind) = work {
        if let Some(own) = m.own.as_ref().filter(|r| r.work.harness == kind) {
            let mut selected = m.clone();
            selected.route = Some(own.clone());
            return choose_row(db, actor, &a.id, &m.id, &choice.effort, &selected).map_err(|_| No::NoModel);
        }
        let harness = m.route.as_ref().map_or("eva", |r| r.work.harness.as_str());
        if kind != harness { return Err(No::NoModel); }
    }
    choose_row(db, actor, &a.id, &m.id, &choice.effort, m).map_err(|_| No::NoModel)
}
