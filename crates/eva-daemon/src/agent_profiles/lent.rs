//! The ChatGPT sign-ins on this computer as models of Eva Native. Codex's own app server asks the
//! model with the sign-in that it has; the tools and the approvals are Eva's (`eva-model-codex`).
//!
//! A sign-in is named by its profile ID, or by [`USUAL`] for the one that Codex itself uses. A lane
//! names the model after it: `lane:<sign-in>/<model>`, or `lane:<sign-in>` for Codex's own choice.
//!
//! Eva's own sign-ins to ChatGPT stand beside them, by a name that begins with `cg_`. They need no
//! other program (`eva_turns::plan`).
use super::*;
use eva_router::{Lane, LaneKind, LaneLimits};
use eva_turns::{codex as app_server, plan};

/// The sign-in that the `codex` program itself uses.
pub(crate) const USUAL: &str = "codex";
const AGENT: &str = "codex";

/// Whether Eva Native can use the sign-ins of this agent. Every other one stays with its own tool.
pub(crate) fn lends(agent: &str) -> bool {
    agent == AGENT
}

/// Whether `id` can name a sign-in that Eva Native uses. It may be missing or signed out.
pub(crate) fn names_sign_in(id: &str) -> bool {
    id == USUAL || native::valid_id(id) || plan::id(id).is_some()
}

fn program(cfg: &EvaConfig, _db: &EvaDb) -> Result<PathBuf> {
    #[cfg(test)]
    let injected = made_up::program(_db);
    #[cfg(not(test))]
    let injected = None;
    binary(cfg, AGENT, injected)
}

/// Eva's own sign-in to ChatGPT cannot answer.
pub(super) const PLAN_ENDED: &str = "Eva's own ChatGPT sign-in has ended. Sign in to ChatGPT again, or choose another model.";

fn parts(target: &str) -> (&str, &str) {
    target.split_once('/').unwrap_or((target, ""))
}

fn row(db: &EvaDb, id: &str) -> Result<Row> {
    let ready = |row: &Row| lends(&row.agent) && row.state == "ready" && row.fingerprint.is_some();
    lookup(db, id).and_then(|row| if ready(&row) { Ok(row) } else { Err(MISSING) })
}

/// The lane of `<sign-in>` or `<sign-in>/<model>`. This starts no program.
pub(crate) fn lane(cfg: &EvaConfig, db: &EvaDb, target: &str) -> Result<Lane> {
    let (id, model) = parts(target);
    if !names_sign_in(id) || (!model.is_empty() && (!codex::valid_model(model) || model.contains(':'))) {
        return Err(MISSING);
    }
    if let Some(own) = plan::id(id) {
        let ready = plan::ready(&db.data_dir()).into_iter().find(|account| account.id == own).ok_or(PLAN_ENDED)?;
        return Ok(plan::lane(&db.data_dir(), &ready, model));
    }
    let bin = program(cfg, db)?;
    let (name, saved, home) = if id == USUAL {
        ("ChatGPT".to_owned(), String::new(), None)
    } else {
        let row = row(db, id)?;
        // A linked sign-in is the usual one of Codex, with a name.
        let home = if row.existing { None } else { Some(native::profile_dir(&db.data_dir(), id, false)?) };
        (row.label, choice(&conn(db)?, id)?.0, home)
    };
    let model = if model.is_empty() { saved } else { model.to_owned() };
    Ok(Lane {
        id: target.to_owned(),
        label: if model.is_empty() { name } else { format!("{model} ({name})") },
        enabled: true,
        kind: LaneKind::Codex {
            bin: bin.to_string_lossy().into_owned(),
            home: home.map(|home| home.to_string_lossy().into_owned()).unwrap_or_default(),
            model,
        },
        purposes: Vec::new(),
        limits: LaneLimits::default(),
        read_only: false,
    })
}

/// The lane name and the level that `model`, `model:level` or `thinking:level` stand for with this
/// sign-in. The level is empty for the model's own.
pub(crate) fn target(id: &str, chosen: &str) -> Result<(String, String)> {
    let chosen = chosen.trim();
    let own_level = chosen.strip_suffix(":default").or_else(|| chosen.strip_suffix(":auto"));
    let (model, effort) = match own_level {
        Some("thinking") => (String::new(), String::new()),
        Some(model) => (model.to_owned(), String::new()),
        None => choice::split(chosen)?,
    };
    Ok((if model.is_empty() { id.to_owned() } else { format!("{id}/{model}") }, effort))
}

/// The lane of a sign-in for `model`, `model:level` or `thinking:level`.
pub(crate) fn chosen(cfg: &EvaConfig, db: &EvaDb, id: &str, chosen: &str) -> Result<Lane> {
    let (target, effort) = target(id, chosen)?;
    let mut lane = lane(cfg, db, &target)?;
    lane.limits.thinking_level = effort;
    Ok(lane)
}

/// The lane for `<sign-in>[/<model>][:<level>]`, as a choice of a model is written.
pub(crate) fn named(cfg: &EvaConfig, db: &EvaDb, choice: &str) -> Result<Lane> {
    match choice.find(['/', ':']) {
        Some(at) if choice[at..].starts_with('/') => chosen(cfg, db, &choice[..at], &choice[at + 1..]),
        Some(at) => chosen(cfg, db, &choice[..at], &format!("thinking{}", &choice[at..])),
        None => chosen(cfg, db, choice, ""),
    }
}

/// Every sign-in that can answer now, each with Codex's own choice of a model. This starts no
/// program, so the usual sign-in counts once Codex said that it has one.
pub(crate) fn lanes(cfg: &EvaConfig, db: &EvaDb) -> Vec<Lane> {
    let usual = program(cfg, db).is_ok_and(|bin| host::state(&bin).0 == "signed_in");
    let saved = saved(db).unwrap_or_default();
    let through_codex = usual.then(|| USUAL.to_owned()).into_iter().chain(saved).filter_map(|id| lane(cfg, db, &id).ok());
    through_codex.chain(own(db)).collect()
}

/// Eva's own sign-ins to ChatGPT, each with the first model that OpenAI lists.
fn own(db: &EvaDb) -> Vec<Lane> {
    let dir = db.data_dir();
    plan::ready(&dir).iter().map(|account| plan::lane(&dir, account, "")).collect()
}

/// [`lanes`], and one for every model that Codex or OpenAI named for a ChatGPT plan so far.
pub(crate) fn pickable(cfg: &EvaConfig, db: &EvaDb) -> Vec<Lane> {
    let mut models = eva_turns::listed_models(eva_turns::CHATGPT);
    // Their names start with the version. The newest comes first.
    models.sort_unstable_by(|a, b| b.cmp(a));
    let with_models = |own: Lane| {
        let listed = plan::id(&own.id).map(|id| {
            let mut models = plan::listed(id);
            models.sort_unstable_by(|a, b| b.cmp(a));
            models
        });
        let each: Vec<Lane> = listed.as_ref().unwrap_or(&models).iter().filter_map(|model| lane(cfg, db, &format!("{}/{model}", own.id)).ok()).collect();
        std::iter::once(own).chain(each)
    };
    lanes(cfg, db).into_iter().flat_map(with_models).collect()
}

fn saved(db: &EvaDb) -> Result<Vec<String>> {
    let conn = conn(db)?;
    let mut stmt = conn
        .prepare("SELECT id FROM agent_profiles WHERE agent=?1 AND state='ready' ORDER BY label COLLATE NOCASE, id")
        .map_err(|_| STORAGE)?;
    let ids = stmt.query_map([AGENT], |r| r.get(0)).map_err(|_| STORAGE)?;
    ids.collect::<rusqlite::Result<_>>().map_err(|_| STORAGE)
}

/// The sign-in that answers when nobody chose a model and none is set up.
pub(crate) fn automatic(cfg: &EvaConfig, db: &EvaDb) -> Option<Lane> {
    let preferred = preferred_for(db, AGENT).ok().flatten();
    preferred.and_then(|id| lane(cfg, db, &id).ok()).or_else(|| lanes(cfg, db).into_iter().next())
}

/// Ask Codex once, when Eva starts, whether it has a sign-in, so that its models are there to
/// choose. Codex answers this from its own files, without the network.
pub(crate) async fn look(cfg: &EvaConfig, db: &EvaDb) {
    if program(cfg, db).is_ok() {
        host::needs_sign_in(AGENT).await;
    }
}

/// Before a turn: the program that is going to answer still has the account that was saved. The
/// usual sign-in has no saved account, so there it only has to have one. This waits for Codex.
pub(crate) fn confirm(db: &EvaDb, lane: &Lane) -> std::result::Result<(), String> {
    let (id, _) = parts(&lane.id);
    let Some(sign_in) = eva_turns::codex_sign_in(lane).filter(|_| names_sign_in(id)) else { return Ok(()) };
    let answer = app_server::account(&sign_in);
    let signed_out = answer.as_ref().is_err_and(app_server::is_sign_in);
    if id == USUAL {
        let bin = Path::new(&sign_in.program);
        match &answer {
            Ok(_) => host::note(bin, host::SignIn::Yes),
            Err(_) if signed_out => host::note(bin, host::SignIn::No),
            Err(_) => (),
        }
        return answer.map(|_| ()).map_err(|e| say(&e));
    }
    let row = row(db, id)?;
    let who = match answer {
        Ok(account) => codex::identify(&account),
        Err(_) if signed_out => Err(SIGN_IN),
        Err(e) => return Err(say(&e)),
    };
    let checked = record(db, &row, who).map(|_| ());
    if checked.is_err() {
        app_server::Servers::installed().end(&sign_in);
    }
    checked.map_err(str::to_owned)
}

/// Before a turn with these lanes: leave out a saved sign-in that now belongs to another account, or
/// stop when it is the chosen one. Any other trouble shows in the turn, which can go on with the
/// next lane. This waits for Codex when a saved sign-in is among them.
pub(crate) fn check_accounts(db: &EvaDb, lanes: &mut Vec<Lane>) -> std::result::Result<(), String> {
    if lanes.first().is_some_and(|lane| changed(db, lane)) {
        return Err(CHANGED.into());
    }
    let mut first = true;
    lanes.retain(|lane| std::mem::take(&mut first) || !changed(db, lane));
    Ok(())
}

/// Whether this is a saved sign-in that now belongs to another account.
pub(crate) fn changed(db: &EvaDb, lane: &Lane) -> bool {
    let (id, _) = parts(&lane.id);
    matches!(lane.kind, LaneKind::Codex { .. })
        && native::valid_id(id)
        && confirm(db, lane).is_err()
        && lookup(db, id).is_ok_and(|row| row.state == "changed")
}

fn say(error: &eva_harness::HarnessError) -> String {
    match error {
        eva_harness::HarnessError::ModelAccount(text) => text.clone(),
        _ => TIMEOUT.to_owned(),
    }
}

/// Codex keeps a sign-in in memory. End its program when the sign-in may have changed.
pub(super) fn forget(cfg: &EvaConfig, db: &EvaDb, id: &str) {
    let Ok(bin) = program(cfg, db) else { return };
    let home = (id != USUAL && !lookup(db, id).is_ok_and(|row| row.existing))
        .then(|| native::profile_dir(&db.data_dir(), id, false).ok())
        .flatten();
    app_server::Servers::installed().end(&app_server::SignIn { program: bin.to_string_lossy().into_owned(), home });
}

/// A sign-in for one message. A saved one cannot be removed or signed in again meanwhile.
pub(crate) struct Lent {
    cfg: EvaConfig,
    db: EvaDb,
    id: String,
    _lease: Option<Lease>,
}

impl Lent {
    pub(crate) async fn take(cfg: &EvaConfig, db: &EvaDb, id: &str) -> std::result::Result<Self, String> {
        let _lease = if id == USUAL || plan::id(id).is_some() { None } else { Some(Lease::claim(db, id, false)?) };
        let lent = Self { cfg: cfg.clone(), db: db.clone(), id: id.to_owned(), _lease };
        let lane = lent.lane("")?;
        let db = db.clone();
        tokio::task::spawn_blocking(move || confirm(&db, &lane)).await.map_err(|_| TIMEOUT)??;
        Ok(lent)
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// The lane for a message, with its `model`, `model:level` or `thinking:level`.
    pub(crate) fn lane(&self, choice: &str) -> Result<Lane> {
        chosen(&self.cfg, &self.db, &self.id, choice)
    }
}

#[cfg(test)]
pub(crate) mod made_up;
#[cfg(all(test, unix))]
mod tests;
