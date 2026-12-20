//! Move model choices between installs. The package is a positive list of data fields.
//! Accounts, tools and skills are references. No credentials, permissions, URLs, paths
//! or commands are part of the format. Only an owner can preview or apply it.
use super::*;
use eva_local::LocalError;
use rusqlite::{Connection, Transaction};
use sha2::{Digest, Sha256};

mod accounts;
mod omp;
#[cfg(test)]
mod tests;

const FORMAT: &str = "eva-setup-v1";
const INVALID: &str =
    "Choose a valid Eva setup package. Only model choices and setup names are allowed.";
const CHANGED: &str = "The package or local setup changed. Preview the import again.";
const UNAVAILABLE: &str = "Could not read the local setup. Check Models and Plugins.";

fn invalid() -> LocalError {
    LocalError::BadRequest(INVALID.into())
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Package {
    format: String,
    /// Only a count leaves the host for choices rejected by export validation.
    #[serde(default)]
    skipped: usize,
    #[serde(default)]
    omp_presets: Vec<omp::Preset>,
    #[serde(default)]
    omp_work_preset: String,
    #[serde(default)]
    models: Vec<accounts::Model>,
    #[serde(default)]
    sign_ins: Vec<accounts::SignIn>,
    #[serde(default)]
    plugins: BTreeSet<String>,
    #[serde(default)]
    skills: BTreeSet<String>,
    #[serde(default)]
    kits: BTreeSet<String>,
    #[serde(default)]
    mcp: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    package: Package,
    #[serde(default)]
    apply: bool,
    #[serde(default)]
    review: Option<String>,
}

#[derive(Default, Serialize)]
struct Plan {
    add: Vec<String>,
    keep: Vec<String>,
    reconnect: Vec<String>,
    #[serde(skip)]
    targets: Vec<String>,
}

fn clean(db: &EvaDb, value: &str) -> bool {
    !value.to_ascii_lowercase().starts_with("sk-")
        && !value.to_ascii_lowercase().starts_with("bearer ")
        && !db.secrets_vault.unsafe_for_memory(value)
}

fn name(db: &EvaDb, value: &str) -> bool {
    value.len() <= 96
        && value.trim() == value
        && value.starts_with(char::is_alphanumeric)
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || " _-+.()".contains(c))
        && clean(db, value)
}

fn inventory(db: &EvaDb, cfg: &EvaConfig) -> Result<Package, LocalError> {
    let unavailable = |_| LocalError::Conflict(UNAVAILABLE.into());
    let store = eva_plugins::PluginStore::open_default(db.data_dir()).map_err(unavailable)?;
    let plugins = store
        .account_records()
        .map_err(unavailable)?
        .into_iter()
        .map(|a| a.service)
        .filter(|s| name(db, s))
        .collect();
    let mcp = eva_mcp::CustomMcpStore::new(db.data_dir())
        .list()
        .map_err(|_| LocalError::Conflict(UNAVAILABLE.into()))?
        .into_iter()
        .filter(|s| s.enabled)
        .map(|s| s.id)
        .filter(|s| name(db, s))
        .collect();
    let skills = crate::agent::discover_skills(&cfg.connectors.skills_dirs)
        .into_iter()
        .map(|s| s.name)
        .filter(|s| name(db, s))
        .collect();
    let kits = cfg
        .agents
        .values()
        .filter_map(|a| a.kits.as_ref())
        .flatten()
        .filter(|s| name(db, s))
        .cloned()
        .collect();
    Ok(Package {
        format: FORMAT.into(),
        plugins,
        skills,
        kits,
        mcp,
        ..Package::default()
    })
}

fn collect(db: &EvaDb, mut package: Package, file: &omp::Config) -> Result<Package, LocalError> {
    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = conn.transaction().map_err(shared::conflict)?;
    let presets = file.presets();
    let count = presets.len();
    package.omp_presets = presets.into_iter().filter(|p| p.valid(db)).collect();
    let work: String = shared::read_setting(&tx, omp_work::KEY)?;
    if package.omp_presets.iter().any(|p| p.name == work) || omp::selector(db, &work) {
        package.omp_work_preset = work;
    }
    let (models, skipped) = accounts::models(db, &tx)?;
    package.skipped = count - package.omp_presets.len() + skipped;
    package.models = models;
    package.sign_ins = accounts::sign_ins(db, &tx)?;
    Ok(package)
}

fn transfer(
    db: &EvaDb,
    actor: &str,
    request: Import,
    local: &Package,
    file: &omp::Config,
) -> Result<Value, LocalError> {
    let p = request.package;
    if p.format != FORMAT
        || p.omp_presets.len() > 512
        || p.models.len() > 512
        || p.sign_ins.len() > 512
        || p.omp_presets.iter().any(|x| !x.valid(db))
        || p.models.iter().any(|m| !m.valid(db))
        || p.sign_ins.iter().any(|s| !s.valid(db))
    {
        return Err(invalid());
    }
    let mut plan = Plan::default();
    for (kind, wanted, present) in [
        ("Plugin", &p.plugins, &local.plugins),
        ("Skill", &p.skills, &local.skills),
        ("Kit", &p.kits, &local.kits),
        ("MCP", &p.mcp, &local.mcp),
    ] {
        for item in wanted {
            if !name(db, item) {
                return Err(invalid());
            }
            let rows = if present.contains(item) {
                &mut plan.keep
            } else {
                &mut plan.reconnect
            };
            rows.push(format!("{kind} · {item}"));
        }
    }

    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    // Serialize competing imports through the same transaction as the model editor.
    let tx = shared::begin_edit(&mut conn)?;
    let change = omp::plan(db, &tx, file, &p, &mut plan, request.apply, actor)?;
    accounts::plan(db, &tx, &p, &mut plan, request.apply, actor)?;
    let bytes = serde_json::to_vec(&(&p, &plan, &plan.targets)).map_err(|_| invalid())?;
    let review = format!("{:x}", Sha256::digest(bytes));
    if request.apply && request.review.as_deref() != Some(&review) {
        return Err(LocalError::Conflict(CHANGED.into()));
    }
    let applied = request.apply && !plan.add.is_empty();
    if applied {
        if let Some(text) = change {
            file.write(&text)?;
        }
        tx.commit().map_err(|_| {
            LocalError::Conflict(
                "Could not save Eva defaults. Preview again to check which OMP presets were added."
                    .into(),
            )
        })?;
        db.append_audit(
            actor,
            "setup_imported",
            &format!("additions={}", plan.add.len()),
        );
    }
    Ok(json!({"applied":applied, "add":plan.add, "keep":plan.keep,
        "reconnect":plan.reconnect, "review":review}))
}

async fn run(state: LocalState, headers: HeaderMap, body: Option<Bytes>) -> Response {
    let actor = match owner(&state.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(db) = state.db else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            UNAVAILABLE,
        );
    };
    let result = tokio::task::spawn_blocking(move || {
        let request = body
            .map(|bytes| {
                if bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
                    return Err(invalid());
                }
                serde_json::from_slice::<Import>(&bytes).map_err(|_| invalid())
            })
            .transpose()?;
        let local = inventory(&db, &state.cfg)?;
        let file = omp::Config::read(state.provider.omp_config_path())?;
        if let Some(request) = request {
            transfer(&db, &actor, request, &local, &file)
        } else {
            let package = collect(&db, local, &file)?;
            serde_json::to_value(package).map_err(|_| invalid())
        }
    })
    .await;
    match result {
        Ok(Ok(value)) => ([("cache-control", "no-store")], Json(value)).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", UNAVAILABLE),
    }
}

pub(super) async fn export(State(state): State<LocalState>, headers: HeaderMap) -> Response {
    run(state, headers, None).await
}

pub(super) async fn import(
    State(state): State<LocalState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    run(state, headers, Some(body)).await
}
