//! Match only local accounts with an explicit provider and label. Never create an
//! account, select an endpoint, or grant access from an import.
use super::*;
use rusqlite::OptionalExtension;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Model {
    provider: String,
    account: String,
    label: String,
    model: String,
    reasoning_effort: String,
    #[serde(default)]
    defaults: BTreeSet<String>,
}

impl Model {
    pub fn valid(&self, db: &EvaDb) -> bool {
        name(db, &self.provider)
            && name(db, &self.account)
            && name(db, &self.label)
            && shared::valid_model(&self.model)
            && clean(db, &self.model)
            && matches!(
                self.reasoning_effort.as_str(),
                "auto" | "default" | "low" | "medium" | "high" | "xhigh" | "max"
            )
            && self
                .defaults
                .iter()
                .all(|h| SHARED_HARNESSES.contains(&h.as_str()))
    }

    fn summary(&self) -> String {
        let label = if self.label == self.account {
            String::new()
        } else {
            format!(" · {}", self.label)
        };
        format!(
            "{} · {}{} · {} ({})",
            self.provider, self.account, label, self.model, self.reasoning_effort
        )
    }
}

fn effort(value: &str) -> &str {
    if value.is_empty() {
        "auto"
    } else {
        value
    }
}

fn global(conn: &Connection) -> Result<Option<String>, LocalError> {
    conn.query_row(
        "SELECT value FROM settings WHERE key=?1",
        [MODEL_ROUTER_DEFAULT_PROVIDER_KEY],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map(|s| s.filter(|v| !v.is_empty()))
    .map_err(shared::conflict)
}

pub(super) fn models(db: &EvaDb, conn: &Connection) -> Result<(Vec<Model>, usize), LocalError> {
    let global = global(conn)?;
    let defaults: HarnessDefaults = shared::read_setting(conn, HARNESS_DEFAULTS_KEY)?;
    let records = shareable_providers(db);
    let models: Vec<_> = records
        .iter()
        .filter(|r| r.supported())
        .map(|r| Model {
            provider: r.provider_name().into(),
            account: r.account_label(&records).unwrap_or(&r.label).into(),
            label: r.label.clone(),
            model: r.model.clone(),
            reasoning_effort: effort(&r.reasoning_effort).into(),
            defaults: SHARED_HARNESSES
                .iter()
                .copied()
                .filter(|h| match defaults.get("local").and_then(|d| d.get(*h)) {
                    Some(entry) => entry.default_account_id == r.connection_id(),
                    None => global.as_ref() == Some(&r.id),
                })
                .map(str::to_owned)
                .collect(),
        })
        .filter(|m| m.valid(db))
        .collect();
    let skipped = records.len() - models.len();
    Ok((models, skipped))
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct SignIn {
    agent: String,
    model: String,
    preferred: bool,
}

impl SignIn {
    pub fn valid(&self, db: &EvaDb) -> bool {
        matches!(
            self.agent.as_str(),
            "codex" | "claude" | "agy" | "omp" | "pi" | "freehand"
        ) && (self.model.is_empty() || (shared::valid_model(&self.model) && clean(db, &self.model)))
    }
}

pub(super) fn sign_ins(db: &EvaDb, conn: &Connection) -> Result<Vec<SignIn>, LocalError> {
    // No identity, profile path, fingerprint, or vendor credential is queried.
    let mut stmt = conn
        .prepare(
            "SELECT a.agent,coalesce(c.model,''),coalesce(c.preferred,0)
         FROM agent_profiles a LEFT JOIN agent_choices c ON c.id=a.id
         ORDER BY 1,2,3",
        )
        .map_err(shared::conflict)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SignIn {
                agent: r.get(0)?,
                model: r.get(1)?,
                preferred: r.get(2)?,
            })
        })
        .map_err(shared::conflict)?;
    let mut items = Vec::new();
    for row in rows {
        let item = row.map_err(shared::conflict)?;
        if item.valid(db) {
            items.push(item);
        }
    }
    Ok(items)
}

pub(super) fn plan(
    db: &EvaDb,
    tx: &Transaction<'_>,
    package: &Package,
    plan: &mut Plan,
    apply: bool,
    actor: &str,
) -> Result<Vec<SharedProviderRecord>, LocalError> {
    let mut local = sign_ins(db, tx)?;
    let preferred = local.iter().any(|s| s.preferred);
    for s in &package.sign_ins {
        let mut label = format!("{} sign-in", crate::model_catalog::engine_label(&s.agent));
        if !s.model.is_empty() {
            label.push_str(&format!(" · {}", s.model));
        }
        if s.preferred {
            label.push_str(" (preferred)");
        }
        if let Some(idx) = local.iter().position(|row| row == s) {
            local.remove(idx);
            plan.keep.push(label);
        } else {
            plan.reconnect.push(format!("{label} · sign in on this computer in Models"));
        }
    }

    let mut records = shareable_providers(db);
    if package.models.is_empty() {
        return Ok(records);
    }
    let global = global(tx)?;
    let mut defaults: HarnessDefaults = shared::read_setting(tx, HARNESS_DEFAULTS_KEY)?;
    let map = defaults.entry("local".into()).or_default();
    let mut additions = Vec::new();
    let mut changed = false;
    let mut seen = BTreeSet::new();
    for item in &package.models {
        let label = item.summary();
        if !seen.insert(item.label.to_lowercase()) {
            return Err(invalid());
        }
        let mut candidates = records.iter().filter(|r| {
            r.account_id.is_none()
                && r.supported()
                && r.provider_name() == item.provider
                && r.label == item.account
        });
        let Some(parent) = candidates.next().filter(|_| candidates.next().is_none()) else {
            plan.reconnect.push(format!(
                "Account · {} · {} ({}) · add it in Models, then import again",
                item.account, item.model, item.provider
            ));
            continue;
        };
        plan.targets.push(parent.id.clone());
        let current = records.iter().find(|r| {
            r.account_id.as_ref().unwrap_or(&r.id) == &parent.id
                && r.model == item.model
                && effort(&r.reasoning_effort) == item.reasoning_effort
        });
        let rec = if let Some(existing) = current {
            plan.keep.push(label.clone());
            existing.clone()
        } else if item.label != item.account
            && parent.can_add_model()
            && item.provider != "OpenAI-compatible"
        {
            let input = shared::ModelInput {
                label: item.label.clone(),
                model: item.model.clone(),
                reasoning_effort: item.reasoning_effort.clone(),
            };
            match shared::prepare_model(db, tx, &records, parent.id.clone(), input) {
                Ok((choice, record)) => {
                    plan.add.push(label.clone());
                    additions.push(choice);
                    records.push(record.clone());
                    record
                }
                Err(shared::AddError::Local(e @ LocalError::Conflict(_))) => return Err(e),
                Err(error) => {
                    let what = if matches!(error, shared::AddError::Effort) { "effort" } else { "model or name" };
                    plan.reconnect.push(format!("Check {what} · {label}"));
                    continue;
                }
            }
        } else {
            plan.reconnect.push(label);
            continue;
        };

        // Restore only empty per-agent slots. A host-wide choice, subscription or
        // unknown custom server always takes precedence over an incoming default.
        for h in &item.defaults {
            let description = format!("{h} default · {label}");
            if map.get(h).map_or(global.as_ref() == Some(&rec.id), |d| {
                d.default_account_id == rec.connection_id()
            }) {
                plan.keep.push(description);
            } else if preferred
                || global.is_some()
                || map.contains_key(h)
                || item.provider == "OpenAI-compatible"
            {
                plan.reconnect
                    .push(format!("Review {description} in Models"));
            } else {
                map.insert(h.clone(), rec.defaults_for(h));
                changed = true;
                plan.add.push(description);
            }
        }
    }
    if apply && !additions.is_empty() {
        shared::append_models(tx, actor, additions)?;
    }
    if apply && changed {
        shared::write_setting(tx, HARNESS_DEFAULTS_KEY, &defaults, actor)?;
    }
    Ok(records)
}
