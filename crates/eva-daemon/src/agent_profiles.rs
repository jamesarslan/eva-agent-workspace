//! Personal, host-local accounts. Only the installed agent can sign in or
//! read its credential store. Eva persists a label and a one-way identity
//! comparison, never account output, a browser link or a sign-in code.

pub(crate) mod choice;
mod claude;
mod codex;
pub(crate) mod host;
mod host_browser;
pub(crate) mod lent;
mod pi;
mod status;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use eva_plugins::profiles as native;
use eva_worklevel::WorkLevel;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    config::EvaConfig, db::EvaDb, model_connections::Accounts, route::BinEnv,
    work_sessions::TrustMode,
};

pub(crate) use codex::Logins;
type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "Check the account and agent in Models, then try again.";
const MISSING: &str =
    "This account is unavailable. Check it in Models or choose a different account.";
const NOT_INSTALLED: &str = "Install this agent on the computer running Eva first.";
const BUSY: &str = "This account is in use. Finish the running session or sign-in first.";
const NAME_TAKEN: &str = "That display name is in use. Choose a different name.";
const ALREADY_LINKED: &str =
    "That profile is already linked. Choose New profile for another account.";
const STORAGE: &str = "Could not update accounts. Check Models before trying again.";
const SIGN_IN: &str = "Sign in with the agent on the Eva host, then check this account.";
const CLAUDE_UPDATE: &str =
    "Claude Code did not report its profile folder. Use version 2.1.268 or newer and check again.";
const CHANGED: &str =
    "The signed-in account changed. Restore the original sign-in or add a new account.";
const MANY: &str = "OMP found several accounts. Choose a separate OMP profile with one sign-in.";
const NO_OMP_OAUTH: &str = "OMP found no OAuth sign-in in this profile. For ChatGPT, sign in through OMP. For Vertex, use OMP with Agent default.";
const OMP_UNVERIFIED: &str = "OMP found a sign-in but could not identify the account. Choose a different profile or use OMP with Agent default.";
const LOGIN_FAILED: &str = "Could not complete sign-in. Try again or use the agent in a terminal.";
const LOGOUT_FAILED: &str = "Could not sign out. Try again or use the agent in a terminal.";
const LINKED_SIGN_OUT: &str =
    "This account uses the sign-in on this computer. Sign out the computer's own sign-in instead.";
const EXPIRED: &str = "Sign-in cancelled or expired. Start again from Models.";
const TIMEOUT: &str = "The agent did not respond. Check the installation and try again.";

/// Whether this is about a sign-in that cannot answer now, so that another model may take over. An
/// account that changed meanwhile is not: a person looks at that first.
pub(crate) fn cannot_answer(reason: &str) -> bool {
    [MISSING, NOT_INSTALLED, SIGN_IN, TIMEOUT, lent::PLAN_ENDED].contains(&reason)
}

/// What a person does about such a sign-in.
pub(crate) fn repair(reason: &str) -> Option<&'static str> {
    match reason {
        SIGN_IN | MISSING | lent::PLAN_ENDED => Some("sign_in"),
        NOT_INSTALLED => Some("account"),
        _ => None,
    }
}

/// A sign-in that Eva Native starts with and that is not ready.
pub(crate) fn absent(id: &str) -> crate::chat_route::Absent {
    crate::chat_route::Absent { id: id.into(), why: MISSING.into() }
}

pub(crate) fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_profiles(
        id TEXT PRIMARY KEY, label TEXT NOT NULL, agent TEXT NOT NULL,
        profile TEXT UNIQUE, fingerprint BLOB, state TEXT NOT NULL DEFAULT 'saved',
        checked_at TEXT, existing INTEGER NOT NULL DEFAULT 0, omp_chatgpt INTEGER NOT NULL DEFAULT 0,
        pi_provider TEXT
    );
    CREATE TABLE IF NOT EXISTS agent_choices(
        id TEXT PRIMARY KEY, model TEXT NOT NULL DEFAULT '', preferred INTEGER NOT NULL DEFAULT 0
    );
    CREATE UNIQUE INDEX IF NOT EXISTS one_preferred_agent ON agent_choices(preferred) WHERE preferred=1;
    CREATE TRIGGER IF NOT EXISTS delete_agent_choice AFTER DELETE ON agent_profiles
    BEGIN DELETE FROM agent_choices WHERE id=OLD.id; END;
    CREATE UNIQUE INDEX IF NOT EXISTS unique_host_account ON agent_profiles(agent)
    WHERE existing=1 AND agent <> 'omp';",
    )
    .map_err(|_| STORAGE)?;
    // Older profiles get a billing label only after a fresh check. Another
    // process may migrate the same database while we open it.
    let column = "SELECT omp_chatgpt FROM agent_profiles LIMIT 0";
    if conn.prepare(column).is_err() {
        let _ = conn.execute("ALTER TABLE agent_profiles ADD COLUMN omp_chatgpt INTEGER NOT NULL DEFAULT 0", []);
        conn.prepare(column).map_err(|_| STORAGE)?;
    }
    // Pi profiles created before this column always used openai-codex.
    let column = "SELECT pi_provider FROM agent_profiles LIMIT 0";
    if conn.prepare(column).is_err() {
        let _ = conn.execute("ALTER TABLE agent_profiles ADD COLUMN pi_provider TEXT", []);
        conn.prepare(column).map_err(|_| STORAGE)?;
    }
    Ok(())
}

pub(crate) fn is_vendor(id: &str) -> bool {
    native::valid_id(id)
}

pub(crate) fn is_pi_profile(db: &EvaDb, id: &str) -> bool {
    cfg!(unix) && lookup(db, id).is_ok_and(|row| row.agent == "pi")
}

// Model preferences also accept plain names and the older tagged syntax.
// A generated profile ID must resolve to an agent available outside Chat.
pub(crate) fn chat_only_or_missing(db: Option<&EvaDb>, choice: &str) -> bool {
    let value = choice.trim();
    let id = value.strip_prefix("vendor_profile:").unwrap_or(value).trim();
    is_vendor(id) && !db.is_some_and(|db| lookup(db, id).is_ok_and(|row| row.agent != "pi"))
}

pub(crate) fn compatible(
    agent: &str,
    preset: &str,
    advisor: bool,
    sandbox: bool,
    trust: TrustMode,
    level: WorkLevel,
) -> Result<()> {
    if sandbox {
        return Err("This project requires a sandbox. Keep Agent default.");
    }
    if advisor || !matches!(preset, "" | "default") {
        return Err("Use the default preset with Advisor off for a named sign-in.");
    }
    if trust.required_work_level() > level {
        return Err("The session exceeds the current safety level. Start a new session.");
    }
    match agent {
        "codex" | "claude" | "omp" => Ok(()),
        "freehand" if !cfg!(unix) => Err("Run Eva and FreeHand together in Linux or WSL."),
        "freehand"
            if matches!(trust, TrustMode::ExperiencedEngineer | TrustMode::Turbo)
                && level == WorkLevel::Turbo =>
        {
            Ok(())
        }
        "freehand" => Err(
            "FreeHand cannot ask before running commands. Choose an agent with approval support.",
        ),
        _ => Err(INVALID),
    }
}

#[cfg(any(windows, test))]
fn windows_profile_binary(env: &BinEnv, agent: &str) -> Option<PathBuf> {
    let exe = env.resolve(agent)
        .filter(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe")));
    // OMP's resolver already searches for standalone executables on Windows.
    // Looking up "omp.exe" separately would ignore a pinned WB_OMP_BIN.
    if agent == "omp" { exe } else { exe.or_else(|| env.resolve(&format!("{agent}.exe"))) }
}

fn binary(cfg: &EvaConfig, agent: &str, injected: Option<PathBuf>) -> Result<PathBuf> {
    #[cfg(not(test))]
    if injected.is_some() {
        return Err(INVALID);
    }
    let env = BinEnv::from_process();
    let path = injected
        .or_else(|| match agent {
            "pi" if cfg!(unix) => crate::freehand_chat::resolve_cli_bin(&env, agent),
            "freehand" if cfg!(unix) => {
                crate::freehand_chat::resolve_freehand_bin_with_env(&cfg.freehand, &env)
            }
            "agy" => crate::freehand_chat::resolve_cli_bin(&env, agent),
            "omp" | "claude" | "codex" => {
                #[cfg(windows)]
                {
                    windows_profile_binary(&env, agent)
                }
                #[cfg(not(windows))]
                crate::freehand_chat::resolve_cli_bin(&env, agent)
            }
            _ => None,
        })
        .filter(|p| p.is_absolute() && p.is_file())
        .ok_or(NOT_INSTALLED)?;
    if cfg!(windows)
        && !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err(NOT_INSTALLED);
    }
    if agent == "pi" {
        return crate::model_connections::pi::checked_bin(&env, Some(path));
    }
    Ok(path)
}

#[derive(Clone)]
struct Row {
    id: String,
    label: String,
    agent: String,
    profile: Option<String>,
    fingerprint: Option<Vec<u8>>,
    state: String,
    checked_at: Option<String>,
    existing: bool,
    omp_chatgpt: bool,
    pi_provider: Option<String>,
}
impl Row {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            label: r.get(1)?,
            agent: r.get(2)?,
            profile: r.get(3)?,
            fingerprint: r.get(4)?,
            state: r.get(5)?,
            checked_at: r.get(6)?,
            existing: r.get(7)?,
            omp_chatgpt: r.get(8)?,
            pi_provider: r.get(9)?,
        })
    }
    fn valid(&self) -> bool {
        self.pi_provider.as_deref().is_none_or(|provider| {
            self.agent == "pi" && pi::PROVIDERS.contains(&provider)
        }) && native::matches_link(
            &self.id,
            &self.agent,
            self.profile.as_deref(),
            self.existing,
        ) && native::valid_label(&self.label)
    }
    fn public(&self, cfg: &EvaConfig, db: &EvaDb) -> Result<Value> {
        self.view(cfg, db, &conn(db)?)
    }

    fn view(&self, cfg: &EvaConfig, db: &EvaDb, c: &Connection) -> Result<Value> {
        let (model, preferred) = choice(c, &self.id)?;
        let program = binary(cfg, &self.agent, None);
        let installed = program.is_ok();
        let program_id = program
            .ok()
            .and_then(|path| native::program_id(&path, &db.data_dir(), &self.id));
        let private = if self.agent == "pi" {
            pi::profile(db, self).is_ok()
        } else {
            native::profile_dir(&db.data_dir(), &self.id, false).is_ok()
        };
        let occupied = in_use(db, &self.id);
        // A running reader may share the account. An exclusive sign-in,
        // readiness check or unlink temporarily prevents starting new work.
        let shared = || native::profile_guard(&db.data_dir(), &self.id, false).is_err();
        let state = if occupied && one_at_a_time(shared) {
            "busy"
        } else if !installed {
            "missing"
        } else if !private && self.agent == "pi" {
            "pi_profile"
        } else if !private {
            "unavailable"
        } else {
            self.state.as_str()
        };
        let detail = match state {
            "busy" => "An account change is in progress. Refresh when it finishes.",
            "missing" => NOT_INSTALLED,
            "changed" => CHANGED,
            "multiple" => MANY,
            "omp_no_oauth" => NO_OMP_OAUTH,
            "omp_unverified" => OMP_UNVERIFIED,
            "claude_update" => CLAUDE_UPDATE,
            "pi_version" => pi::VERSION,
            "pi_profile" => pi::PRIVATE,
            "sign_in" if self.agent == "pi" => pi::SIGN_IN,
            "sign_in" => SIGN_IN,
            "unavailable" => MISSING,
            "timeout" => TIMEOUT,
            "ready" => "Checked with the agent. Eva checks again before use.",
            _ => "Saved. Sign in or check an existing sign-in.",
        };
        let billing = match self.agent.as_str() {
            "omp" if state == "ready" && self.fingerprint.is_some() && self.omp_chatgpt => "ChatGPT via OMP",
            "omp" => "OMP profile",
            "claude" => "Claude account",
            "freehand" | "codex" => "ChatGPT account",
            "pi" => pi::billing(self),
            _ => "",
        };
        let mut out = json!({"id":self.id,"label":self.label,"agent":self.agent,"installed":installed,
            "model":model, "preferred":preferred,
            "chat_allowed":chat_allowed(db, &self.agent),
            "ready":state=="ready" && self.fingerprint.is_some(),"state":state,"detail":detail,
            "billing":billing,"native":lent::lends(&self.agent),"program_id":program_id,"checked_at":self.checked_at,"in_use":occupied,"existing":self.existing});
        if let Some(name) = &self.profile {
            out["profile"] = json!(name);
        }
        if host_browser::supports(&self.agent) {
            let available = installed && private && !occupied;
            out["can_open_browser"] = json!(available && host_browser::has_desktop() && host_browser::eligible(self));
            if self.agent == "claude" {
                out["can_sign_in"] = json!(available && claude::eligible(self));
            }
        }
        if self.agent == "pi" {
            out["provider"] = json!(pi::provider(self));
            out["can_sign_in"] = json!(cfg!(unix) && !occupied && installed && private
                && self.fingerprint.is_none() && state != "pi_version");
            out["chat_allowed"] = json!(cfg!(unix) && out["ready"] == true && pi::valid_model(&model));
            if state == "ready" {
                out["detail"] = json!(if model.is_empty() {
                    "Choose a model to use Pi Chat. Pi verifies the profile, not the signed-in person."
                } else {
                    "Pi verifies the profile, not the signed-in person. Chat only, without tools."
                });
            }
        }
        Ok(out)
    }
    fn command(&self, db: &EvaDb, bin: &Path) -> Result<Command> {
        let mut cmd = Command::new(bin);
        crate::hide_console_window(&mut cmd);
        let path = self.bind(db, &mut cmd)?;
        cmd.current_dir(path);
        Ok(cmd)
    }
    fn bind(&self, db: &EvaDb, cmd: &mut Command) -> Result<PathBuf> {
        let bind = if self.existing {
            native::bind_existing
        } else {
            native::bind
        };
        bind(
            cmd,
            &db.data_dir(),
            &self.id,
            &self.agent,
            self.profile.as_deref(),
        )
    }
}
const SELECT: &str =
    "SELECT id,label,agent,profile,fingerprint,state,checked_at,existing,omp_chatgpt,pi_provider FROM agent_profiles";
fn conn(db: &EvaDb) -> Result<Connection> {
    db.open_conn().map_err(|_| STORAGE)
}
fn lookup(db: &EvaDb, id: &str) -> Result<Row> {
    lookup_in(&conn(db)?, id)
}
/// How the person called this sign-in, also when it is not ready.
pub(crate) fn label(db: &EvaDb, id: &str) -> Option<String> {
    if let Some(own) = eva_turns::plan::id(id) {
        let accounts = eva_turns::plan::accounts(&db.data_dir()).list().ok()?;
        return accounts.into_iter().find(|account| account.id == own).map(|account| account.label);
    }
    lookup(db, id).ok().map(|row| row.label)
}
fn lookup_in(c: &Connection, id: &str) -> Result<Row> {
    if !native::valid_id(id) {
        return Err(INVALID);
    }
    c.query_row(&format!("{SELECT} WHERE id=?1"), [id], Row::read)
        .optional()
        .map_err(|_| STORAGE)?
        .filter(Row::valid)
        .ok_or(MISSING)
}
pub(crate) fn chat_allowed(db: &EvaDb, agent: &str) -> bool {
    match agent {
        "codex" | "omp" | "claude" => true,
        "pi" => cfg!(unix),
        "freehand" => {
            !cfg!(windows) && eva_worklevel::current_level(&db.data_dir()) == WorkLevel::Turbo
        }
        _ => false,
    }
}

fn can_prefer(db: &EvaDb, c: &Connection, row: &Row) -> Result<bool> {
    Ok(row.state == "ready" && row.fingerprint.is_some() && chat_allowed(db, &row.agent)
        && (row.agent != "pi" || (pi::profile(db, row).is_ok()
            && pi::valid_model(&choice(c, &row.id)?.0))))
}

fn choice(c: &Connection, id: &str) -> Result<(String, bool)> {
    c.query_row("SELECT model,preferred FROM agent_choices WHERE id=?1", [id],
        |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(|_| STORAGE)
        .map(Option::unwrap_or_default)
}

pub(crate) fn list(cfg: &EvaConfig, db: &EvaDb, c: &Connection) -> Result<Vec<Value>> {
    let mut stmt = c
        .prepare(&format!("{SELECT} ORDER BY label COLLATE NOCASE,id"))
        .map_err(|_| STORAGE)?;
    let rows = stmt.query_map([], Row::read).map_err(|_| STORAGE)?;
    let mut out = Vec::new();
    for row in rows {
        let row = row.map_err(|_| STORAGE)?;
        if row.valid() {
            out.push(row.view(cfg, db, c)?);
        }
    }
    Ok(out)
}

pub(crate) fn list_all(cfg: &EvaConfig, db: &EvaDb) -> Result<Vec<Value>> {
    let c = conn(db)?;
    list(cfg, db, &c)
}

/// File detection, plus what an earlier check found. Never start an agent, query its identity
/// or open the host browser just because the owner visited Models.
pub(crate) fn sign_in_options(cfg: &EvaConfig) -> Value {
    let desktop = host_browser::has_desktop();
    let mut options = serde_json::Map::new();
    for (agent, setup) in [
        ("codex", "https://developers.openai.com/codex/cli/"),
        ("omp", "https://github.com/can1357/oh-my-pi"),
        (
            "pi",
            "https://github.com/earendil-works/pi/tree/main/packages/coding-agent",
        ),
        ("claude", "https://code.claude.com/docs/en/setup"),
        ("freehand", "https://github.com/microsoft/FreeHand"),
        // One sign-in, kept by Antigravity itself. It has no profiles to add.
        ("agy", "https://antigravity.google/docs/getting-started/"),
    ] {
        let installed = binary(cfg, agent, None).is_ok();
        options.insert(
            agent.into(),
            json!({
                "installed": installed,
                "native": lent::lends(agent),
                "host_browser": installed && desktop && host_browser::supports(agent),
                "setup": setup,
            }),
        );
    }
    let mut options = Value::Object(options);
    options["claude"]["manual_login"] = options["claude"]["installed"].clone();
    options["agy"] = json!({"installed": host::view("agy")["installed"], "native": false, "host_browser": false});
    for agent in ["codex", "claude", "agy", "pi"] {
        let known = host::view(agent);
        for key in ["sign_in", "checked_at", "models"] {
            options[agent][key] = known[key].clone();
        }
    }
    if cfg!(unix) {
        options["pi"]["providers"] = json!(pi::PROVIDERS);
        // Only report models the installed program has already named. Looking
        // at the Work launcher or a connected computer never starts it.
        for program in eva_acp::Program::ALL {
            let known = host::view(program.id());
            options[program.id()] = json!({
                "installed": known["installed"], "sign_in": known["sign_in"],
                "checked_at": known["checked_at"], "models": known["models"],
            });
        }
    }
    options
}

/// Keep the same account identity on a paired message as in the local picker.
/// A profile that needs attention must fail acquisition, never fall back silently.
pub(crate) fn preferred_for(db: &EvaDb, agent: &str) -> Result<Option<String>> {
    conn(db)?.query_row(
        "SELECT a.id FROM agent_choices c JOIN agent_profiles a ON c.id=a.id
         WHERE c.preferred=1 AND a.agent=?1",
        [agent], |r| r.get(0),
    ).optional().map_err(|_| STORAGE)
}

pub(crate) fn set_preferred_profile(db: &EvaDb, id: &str, actor: &str) -> Result<()> {
    let mut c = conn(db)?;
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    let row = lookup_in(&tx, id)?;
    if !can_prefer(db, &tx, &row)? {
        return Err(MISSING);
    }
    crate::local::clear_shared_default(&tx, Some(&row.agent), actor).map_err(|_| STORAGE)?;
    crate::local::menu::release_work(&tx, None, actor).map_err(|_| STORAGE)?;
    tx.execute("UPDATE agent_choices SET preferred=0 WHERE preferred=1", [])
        .map_err(|_| STORAGE)?;
    tx.execute(
        "INSERT INTO agent_choices(id,preferred) VALUES(?1,1)
         ON CONFLICT(id) DO UPDATE SET preferred=1",
        [id],
    )
    .map_err(|_| STORAGE)?;
    tx.commit().map_err(|_| STORAGE)
}

#[cfg(test)]
fn add(db: &EvaDb, agent: String, label: String, profile: Option<String>) -> Result<Row> {
    register(db, agent, label, profile, false)
}
#[cfg(test)]
fn register(db: &EvaDb, agent: String, label: String, profile: Option<String>, existing: bool) -> Result<Row> {
    register_provider(db, agent, label, profile, existing, None)
}
fn register_provider(
    db: &EvaDb,
    agent: String,
    label: String,
    profile: Option<String>,
    existing: bool,
    provider: Option<String>,
) -> Result<Row> {
    let id = format!("vp_{}", Uuid::new_v4().simple());
    if !native::valid_label(&label)
        || provider.as_deref().is_some_and(|p| agent != "pi" || !pi::PROVIDERS.contains(&p))
        || profile
            .as_deref()
            .is_some_and(|p| !native::valid_profile(p))
    {
        return Err(INVALID);
    }
    let existing = existing || profile.is_some();
    let profile = profile.or_else(|| {
        (agent == "omp").then(|| {
            if existing {
                "default".to_owned()
            } else {
                format!("eva-{}", &id[3..])
            }
        })
    });
    if !native::matches_link(&id, &agent, profile.as_deref(), existing) {
        return Err(INVALID);
    }
    let mut c = conn(db)?;
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    let mut name_taken = false;
    {
        let mut query = tx
            .prepare("SELECT label,profile FROM agent_profiles")
            .map_err(|_| STORAGE)?;
        let rows = query
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(|_| STORAGE)?;
        let folded = label.to_lowercase();
        for r in rows {
            let (name, p) = r.map_err(|_| STORAGE)?;
            if profile.is_some() && p == profile {
                return Err(ALREADY_LINKED);
            }
            name_taken |= name.to_lowercase() == folded;
        }
    }
    if existing
        && agent != "omp"
        && tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_profiles WHERE existing=1 AND agent=?1)",
                [&agent],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|_| STORAGE)?
    {
        return Err(ALREADY_LINKED);
    }
    // Renaming alone cannot fix an existing link. Check that first even
    // when the same display name was also submitted from another tab.
    if name_taken {
        return Err(NAME_TAKEN);
    }
    tx.execute(
        "INSERT INTO agent_profiles(id,label,agent,profile,existing,pi_provider) VALUES(?,?,?,?,?,?)",
        params![id, label, agent, profile, existing, provider],
    )
    .map_err(|_| STORAGE)?;
    native::profile_dir(&db.data_dir(), &id, true)?;
    drop(native::profile_guard(&db.data_dir(), &id, true)?);
    tx.commit().map_err(|_| STORAGE)?;
    lookup(db, &id)
}

// Every process uses the same per-account lock. Readers can run together.
// An interactive terminal holds the writer lock while a user signs in.
pub(crate) fn in_use(db: &EvaDb, id: &str) -> bool {
    one_at_a_time(|| native::profile_guard(&db.data_dir(), id, true).is_err())
}

/// A status read holds the account lock for a moment. Two reads at once must not
/// see each other as a running session, and neither may stop a new one.
fn one_at_a_time<T>(lock: impl FnOnce() -> T) -> T {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    lock()
}

struct Lease {
    _guard: native::ProfileGuard,
}
impl Lease {
    fn claim(db: &EvaDb, id: &str, edit: bool) -> Result<Self> {
        // Do not create a lock for an unknown account. The caller reads the
        // row again while holding the lock so an intervening unlink wins.
        lookup(db, id)?;
        one_at_a_time(|| native::profile_guard(&db.data_dir(), id, edit))
            .map(|_guard| Self { _guard })
            .map_err(|_| BUSY)
    }
}

struct Identity {
    provider: String,
    key: String,
}
impl Identity {
    fn fingerprint(&self, id: &str) -> Vec<u8> {
        let mut h = Sha256::new();
        for part in [id, &self.provider, &self.key] {
            h.update((part.len() as u64).to_be_bytes());
            h.update(part.as_bytes());
        }
        h.finalize().to_vec()
    }
}
fn state(db: &EvaDb, row: &Row, name: &str, verified: Option<(&[u8], &str)>) -> Result<Row> {
    // Keep an allowlisted display flag only. Never expose an arbitrary provider
    // string, organization or login name from the installed tool.
    let omp_chatgpt = row.agent == "omp" && matches!(verified, Some((_, "openai-codex")));
    let fingerprint = verified.map(|(hash, _)| hash);
    let saved = conn(db)?
        .execute(
            "UPDATE agent_profiles SET state=?1,checked_at=?2,fingerprint=coalesce(fingerprint,?3),omp_chatgpt=?5
         WHERE id=?4 AND (fingerprint IS NULL OR ?3 IS NULL OR fingerprint=?3)",
            params![name, chrono::Utc::now().to_rfc3339(), fingerprint, row.id, omp_chatgpt],
        )
        .map_err(|_| STORAGE)?;
    if saved != 1 {
        return Err(CHANGED);
    }
    lookup(db, &row.id)
}
fn record(db: &EvaDb, row: &Row, check: Result<Identity>) -> Result<(Row, String)> {
    match check {
        Ok(identity) => {
            let hash = identity.fingerprint(&row.id);
            if row.fingerprint.as_ref().is_some_and(|old| *old != hash) {
                state(db, row, "changed", None)?;
                return Err(CHANGED);
            }
            Ok((state(db, row, "ready", Some((&hash, &identity.provider)))?, identity.provider))
        }
        Err(e) => {
            let name = match e {
                MANY => "multiple",
                NO_OMP_OAUTH => "omp_no_oauth",
                OMP_UNVERIFIED => "omp_unverified",
                CLAUDE_UPDATE => "claude_update",
                pi::VERSION => "pi_version",
                pi::PRIVATE => "pi_profile",
                TIMEOUT => "timeout",
                NOT_INSTALLED => "missing",
                _ => "sign_in",
            };
            state(db, row, name, None)?;
            Err(e)
        }
    }
}

pub(crate) struct Selected {
    db: EvaDb,
    row: Row,
    bin: PathBuf,
    provider: String,
    pi: Option<pi::Chat>,
    _lease: Lease,
}
impl std::fmt::Debug for Selected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selected")
            .field("agent", &self.row.agent)
            .finish_non_exhaustive()
    }
}
impl Selected {
    pub(crate) fn agent(&self) -> &str {
        &self.row.agent
    }
    pub(crate) fn id(&self) -> &str {
        &self.row.id
    }
    pub(crate) fn freehand_home(&self) -> Result<PathBuf> {
        let mut cmd = Command::new(&self.bin);
        self.bind(&mut cmd)?;
        cmd.get_envs()
            .find_map(|(k, v)| {
                (k == "FREEHAND_HOME")
                    .then_some(v)
                    .flatten()
                    .map(PathBuf::from)
            })
            .ok_or(INVALID)
    }
    pub(crate) fn bin(&self) -> &Path {
        &self.bin
    }
    pub(crate) fn omp_provider(&self) -> Option<&str> {
        (self.row.agent == "omp").then_some(&self.provider)
    }
    pub(crate) fn pi_route(&self) -> Option<(&str, &str)> {
        self.pi.as_ref().map(|p| (self.provider.as_str(), p.model.as_str()))
    }
    pub(crate) fn bind(&self, cmd: &mut Command) -> Result<()> {
        if cmd.get_program() != self.bin.as_os_str() || cmd.get_args().next().is_some() {
            return Err(INVALID);
        }
        if self.row.agent == "pi" {
            return self.pi.as_ref().ok_or(INVALID)?.bind(&self.db, &self.row, cmd);
        }
        self.row.bind(&self.db, cmd)?;
        if let Some(provider) = self.omp_provider() {
            cmd.args(["--offline", "--provider", provider]);
        }
        Ok(())
    }
    /// Use the model and effort chosen for this message or session, or the account's saved model.
    pub(crate) fn apply_model(&self, chosen: Option<&str>, args: &mut Vec<String>) -> Result<()> {
        let (saved, _) = choice(&conn(&self.db)?, &self.row.id)?;
        choice::apply(&self.row.agent, chosen, &saved, args)
    }
    pub(crate) async fn recheck(&self) -> Result<()> {
        let row = lookup(&self.db, &self.row.id)?;
        if row.fingerprint != self.row.fingerprint || row.state != "ready" {
            return Err(MISSING);
        }
        let check = status::probe(&self.db, &row, &self.bin).await;
        record(&self.db, &row, check).map(|_| ())
    }
}
pub(crate) async fn acquire(
    cfg: &EvaConfig,
    db: &EvaDb,
    id: &str,
    agent: &str,
    injected: Option<PathBuf>,
) -> Result<Arc<Selected>> {
    let lease = Lease::claim(db, id, false)?;
    let row = lookup(db, id)?;
    if row.agent != agent || row.fingerprint.is_none() || row.state != "ready" {
        return Err(MISSING);
    }
    let bin = binary(cfg, agent, injected)?;
    let (row, provider) = record(db, &row, status::probe(db, &row, &bin).await)?;
    let pi = if agent == "pi" {
        Some(pi::Chat::prepare(db, &row, &bin).await?)
    } else {
        None
    };
    Ok(Arc::new(Selected {
        db: db.clone(),
        row,
        provider,
        pi,
        bin,
        _lease: lease,
    }))
}

#[cfg(test)]
pub(crate) fn seed_test(db: &EvaDb, id: &str, agent: &str, provider: &str, identity: &str) {
    assert!(native::valid_id(id));
    let name = (agent == "omp").then(|| format!("eva-{}", &id[3..]));
    native::profile_dir(&db.data_dir(), id, true).unwrap();
    let fp = Identity {
        provider: provider.into(),
        key: identity.into(),
    }
    .fingerprint(id);
    conn(db).unwrap().execute("INSERT INTO agent_profiles(id,label,agent,profile,fingerprint,state) VALUES(?1,?2,?3,?4,?5,'ready')",params![id,format!("Test {agent} {}",&id[3..]),agent,name,fp]).unwrap();
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    /// The default route of an installed agent. Sent when the owner picks it or presses Recheck.
    Host {
        agent: String,
        #[serde(default)]
        recheck: bool,
    },
    Models { id: String },
    SetModel { id: String, model: String },
    Prefer { id: String, enabled: bool },
    Add {
        agent: String,
        label: String,
        profile: Option<String>,
        provider: Option<String>,
        #[serde(default)]
        existing: bool,
    },
    Check {
        id: String,
    },
    Remove {
        id: String,
    },
    SignIn {
        id: String,
        method: String,
    },
    SubmitClaudeCode {
        request_id: String,
        code: String,
    },
    SignOut {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        agent: Option<String>,
    },
    Poll {
        request_id: String,
    },
    Cancel {
        request_id: String,
    },
}

fn logout_args(agent: &str) -> Result<&'static [&'static str]> {
    match agent {
        "codex" => Ok(eva_plugins::sign_ins::CODEX.logout),
        "claude" => Ok(eva_plugins::sign_ins::CLAUDE.logout),
        "agy" => Ok(eva_plugins::sign_ins::ANTIGRAVITY.logout),
        _ => Err(INVALID),
    }
}

async fn run_logout(mut cmd: Command) -> Result<()> {
    use std::process::Stdio;
    crate::hide_console_window(&mut cmd);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let child = tokio::process::Command::from(cmd).kill_on_drop(true).status();
    match tokio::time::timeout(Duration::from_secs(15), child).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(_)) => Err(LOGOUT_FAILED),
        Ok(Err(_)) => Err(NOT_INSTALLED),
        Err(_) => Err(TIMEOUT),
    }
}

async fn sign_out_using(
    cfg: &EvaConfig,
    db: &EvaDb,
    id: Option<String>,
    agent: Option<String>,
    injected: Option<PathBuf>,
) -> Result<Value> {
    match (id.as_deref(), agent.as_deref()) {
        (Some(id), None) if !id.is_empty() => {
            let _lease = Lease::claim(db, id, true)?;
            let row = lookup(db, id)?;
            if row.existing {
                return Err(LINKED_SIGN_OUT);
            }
            let args = logout_args(&row.agent)?;
            let bin = binary(cfg, &row.agent, injected)?;
            if lent::lends(&row.agent) {
                lent::forget(cfg, db, id);
            }
            let mut cmd = row.command(db, &bin)?;
            cmd.args(args);
            let ran = run_logout(cmd).await;
            let checked = status::probe(db, &row, &bin).await;
            if let Err(STORAGE) = record(db, &row, checked) {
                return Err(STORAGE);
            }
            ran?;
            Ok(json!({"ok": true}))
        }
        (None, Some(agent)) => {
            let args = logout_args(agent)?;
            let linked = conn(db)?
                .query_row(&format!("{SELECT} WHERE agent=?1 AND existing=1"), [agent], Row::read)
                .optional()
                .map_err(|_| STORAGE)?
                .filter(Row::valid);
            let _lease = match &linked {
                Some(row) => Some(Lease::claim(db, &row.id, true)?),
                None => None,
            };
            let bin = binary(cfg, agent, injected)?;
            if lent::lends(agent) {
                lent::forget(cfg, db, lent::USUAL);
            }
            let mut cmd = Command::new(&bin);
            cmd.args(args)
                .current_dir(std::env::temp_dir())
                .env_remove("EVA_API_BEARER_TOKEN");
            let ran = run_logout(cmd).await;
            host::recheck_sign_in(agent, &bin).await;
            if let Some(row) = linked {
                let checked = status::probe(db, &row, &bin).await;
                if let Err(STORAGE) = record(db, &row, checked) {
                    return Err(STORAGE);
                }
            }
            ran?;
            Ok(json!({"ok": true}))
        }
        _ => Err(INVALID),
    }
}

async fn profile_models(cfg: &EvaConfig, db: &EvaDb, row: &Row) -> Result<Vec<Value>> {
    if !matches!(row.agent.as_str(), "codex" | "pi") || row.state != "ready" { return Err(MISSING); }
    let bin = binary(cfg, &row.agent, None)?;
    record(db, row, status::probe(db, row, &bin).await)?;
    if row.agent == "pi" {
        let names = pi::models(db, row, &bin).await?;
        return Ok(names.into_iter().map(|id| json!({"id":id,"label":id,"efforts":[]})).collect());
    }
    Ok(codex::models(row.command(db, &bin)?).await?.iter().map(codex::Model::view).collect())
}

/// The models a saved sign-in offers now, asked from the vendor's own tool.
pub(crate) async fn saved_models(cfg: &EvaConfig, db: &EvaDb, id: &str) -> Result<Vec<Value>> {
    let _lease = Lease::claim(db, id, true)?;
    let row = lookup(db, id)?;
    if row.agent == "claude" { Ok(host::claude_models()) } else { profile_models(cfg, db, &row).await }
}

/// The same for the sign-in a vendor's tool already has on this computer.
pub(crate) async fn host_models(agent: &str) -> Result<Vec<Value>> {
    let said = host::check(agent, true).await?;
    let models = said["models"].as_array().filter(|m| !m.is_empty()).cloned();
    match (said["sign_in"].as_str(), models) {
        (Some("signed_out" | "missing"), _) => Err(SIGN_IN),
        (_, Some(models)) => Ok(models),
        _ => Err(TIMEOUT),
    }
}

async fn change(accounts: Arc<Accounts>, owner: String, action: Request) -> Result<Value> {
    let db = &accounts.db;
    let cfg = &accounts.cfg;
    let profile = match action {
        Request::Host { agent, recheck } => {
            if recheck && lent::lends(&agent) {
                lent::forget(cfg, db, lent::USUAL);
            }
            let said = host::check(&agent, recheck).await?;
            if recheck && said["sign_in"] == "signed_in" {
                crate::local::menu::health::cleared(db, &format!("host:{agent}"));
            }
            return Ok(said);
        }
        Request::Prefer { id, enabled } => {
            if enabled {
                set_preferred_profile(db, &id, &owner)?;
            } else {
                lookup(db, &id)?;
                conn(db)?.execute("UPDATE agent_choices SET preferred=0 WHERE id=?1", [&id])
                    .map_err(|_| STORAGE)?;
            }
            lookup(db, &id)?
        }
        Request::Models { id } => {
            let choices = saved_models(cfg, db, &id).await?;
            let models: Vec<_> = choices.iter().map(|m| m["id"].clone()).collect();
            return Ok(json!({"models":models,"choices":choices}));
        }
        Request::SetModel { id, model } => {
            let _lease = Lease::claim(db, &id, true)?;
            let row = lookup(db, &id)?;
            let valid = match row.agent.as_str() {
                "pi" => pi::valid_model(&model),
                "codex" => model.is_empty() || codex::valid_model(&model),
                _ => false,
            };
            if !valid || (!model.is_empty() && !profile_models(cfg, db, &row).await?.iter().any(|m| m["id"] == model)) {
                return Err(INVALID);
            }
            conn(db)?.execute("INSERT INTO agent_choices(id,model) VALUES(?1,?2)
                ON CONFLICT(id) DO UPDATE SET model=excluded.model", params![id,model]).map_err(|_| STORAGE)?;
            row
        }
        Request::Add {
            agent,
            label,
            profile,
            provider,
            existing,
        } => register_provider(db, agent, label, profile, existing, provider)?,
        Request::Check { id } => {
            let _lease = Lease::claim(db, &id, true)?;
            let row = lookup(db, &id)?;
            if lent::lends(&row.agent) {
                lent::forget(cfg, db, &id);
            }
            let result = match binary(cfg, &row.agent, None) {
                Ok(bin) => status::probe(db, &row, &bin).await,
                Err(e) => Err(e),
            };
            match record(db, &row, result) {
                Ok((updated, _)) => {
                    crate::local::menu::health::cleared(db, &id);
                    updated
                }
                Err(STORAGE) => return Err(STORAGE),
                Err(_) => lookup(db, &id)?,
            }
        }
        Request::Remove { id } => {
            let _lease = Lease::claim(db, &id, true)?;
            if lent::lends(&lookup(db, &id)?.agent) {
                lent::forget(cfg, db, &id);
            }
            if conn(db)?
                .execute("DELETE FROM agent_profiles WHERE id=?1", [&id])
                .map_err(|_| STORAGE)?
                != 1
            {
                return Err(MISSING);
            }
            // The folder, history and vendor sign-in belong to the agent.
            return Ok(json!({"removed":true}));
        }
        Request::SignIn { id, method } => {
            lent::forget(cfg, db, &id);
            return codex::begin(accounts, &owner, &id, &method).await
        }
        Request::SubmitClaudeCode { request_id, code } => {
            return codex::submit_claude_code(&accounts, &owner, &request_id, code)
        }
        Request::SignOut { id, agent } => {
            return sign_out_using(cfg, db, id, agent, None).await;
        }
        Request::Poll { request_id } => {
            return codex::progress(&accounts, &owner, &request_id, false)
        }
        Request::Cancel { request_id } => {
            return codex::progress(&accounts, &owner, &request_id, true)
        }
    };
    Ok(json!({"profile":profile.public(cfg,db)?}))
}

pub(crate) async fn act(
    State(accounts): State<Arc<Accounts>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let mut res = match crate::work_sessions_api::check_owner(&accounts.cfg, &headers) {
        Err(r) => r,
        Ok(who) => {
            let json = headers
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"));
            let parsed = if json {
                serde_json::from_slice::<Request>(&bytes).ok()
            } else {
                None
            };
            let result = match parsed {
                Some(a) => change(accounts, who.to_ascii_lowercase(), a).await,
                None => Err(INVALID),
            };
            match result {
                Ok(v) => Json(v).into_response(),
                Err(error) => {
                    let status = match error {
                        BUSY | NAME_TAKEN | ALREADY_LINKED | CHANGED | MISSING => StatusCode::CONFLICT,
                        EXPIRED => StatusCode::GONE,
                        STORAGE => StatusCode::SERVICE_UNAVAILABLE,
                        TIMEOUT => StatusCode::GATEWAY_TIMEOUT,
                        _ => StatusCode::BAD_REQUEST,
                    };
                    let code = match error {
                        NAME_TAKEN => "agent_profile_name_taken",
                        ALREADY_LINKED => "agent_profile_already_linked",
                        _ => "agent_profile",
                    };
                    (status, Json(json!({"error":error,"code":code}))).into_response()
                }
            }
        }
    };
    res.headers_mut().insert(
        "cache-control",
        axum::http::HeaderValue::from_static("no-store"),
    );
    res
}
