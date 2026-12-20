//! Additional model choices are data, never independent credentials. Join by
//! immutable account ID each time a route is resolved (including after restart).
use super::*;
use rusqlite::{Connection, Transaction};

const MODELS: &str = "model_router.models";
pub(in crate::local) const MODELS_ATTACHED: &str =
    "Remove the saved models under this account before removing the account.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::local) struct SavedModel {
    id: String,
    account_id: String,
    label: String,
    model: String,
    reasoning_effort: String,
    created_at: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::local) struct ModelInput {
    pub(in crate::local) label: String,
    pub(in crate::local) model: String,
    pub(in crate::local) reasoning_effort: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateProviderInput {
    model: String,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    label: Option<String>,
}

impl SharedProviderRecord {
    pub(in crate::local) fn can_add_model(&self) -> bool {
        self.account_id.is_none() && !self.eva_local() && self.supported() && self.stored_slot_valid()
    }

    pub(crate) fn account_label<'a>(&self, providers: &'a [Self]) -> Option<&'a str> {
        let id = self.account_id.as_ref()?;
        providers
            .iter()
            .find(|p| p.account_id.is_none() && &p.id == id)
            .map(|p| p.label.as_str())
    }
}

pub(crate) fn is_free_model(model: &str) -> bool {
    model == crate::model_connections::MODEL || model.ends_with(":free")
}

fn free_model(model: &str) -> bool {
    is_free_model(model)
}

fn effort(value: &str) -> &str {
    if value.is_empty() {
        "auto"
    } else {
        value
    }
}

impl SavedModel {
    fn resolve(&self, parent: &SharedProviderRecord) -> Option<SharedProviderRecord> {
        if self.account_id != parent.id
            || !parent.can_add_model()
            || !self
                .id
                .strip_prefix("model-")
                .is_some_and(|id| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()))
            || crate::model_connections::account_name(&self.label).is_err()
        {
            return None;
        }
        let model = self.model.as_str();
        let reason = effort(&self.reasoning_effort);
        let base = parent.api_base();
        let allowed = if parent.provider == "openrouter" {
            !free_model(&parent.model) || free_model(model)
        } else if base == DEEPSEEK_API_BASE {
            matches!(model, "deepseek-flash" | "deepseek-v4-pro")
                && matches!(reason, "auto" | "low" | "high" | "max")
        } else if base == XAI_API_BASE {
            reason != "max"
        } else {
            reason == "auto" || !HOSTED_APIS.iter().any(|(_, _, url)| *url == base)
        };
        let rec = SharedProviderRecord {
            account_id: Some(parent.id.clone()),
            id: self.id.clone(),
            label: self.label.clone(),
            model: self.model.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
            created_at: self.created_at.clone(),
            ..parent.clone()
        };
        (allowed && rec.supported()).then_some(rec)
    }
}

pub(in crate::local) fn all(conn: &Connection) -> Result<Vec<SharedProviderRecord>, LocalError> {
    let mut records: Vec<SharedProviderRecord> = read_setting(conn, MODEL_ROUTER_PROVIDERS_KEY)?;
    let choices: Vec<SavedModel> = read_setting(conn, MODELS)?;
    if choices.is_empty() {
        return Ok(records);
    }
    // Never chain one saved model through another, or pick between duplicate IDs.
    let mut ids = std::collections::HashMap::new();
    for (pos, id) in records
        .iter()
        .map(|r| &r.id)
        .chain(choices.iter().map(|c| &c.id))
        .enumerate()
    {
        ids.entry(id.clone())
            .and_modify(|v| *v = None)
            .or_insert(Some(pos));
    }
    let parents = records.len();
    for choice in choices {
        let Some(&Some(index)) = ids.get(&choice.account_id) else {
            continue;
        };
        if index < parents && ids[&choice.id].is_some() {
            if let Some(record) = choice.resolve(&records[index]) {
                records.push(record);
            }
        }
    }
    Ok(records)
}

pub(in crate::local) enum AddError {
    Local(LocalError),
    Conflict(&'static str, &'static str),
}
impl From<LocalError> for AddError {
    fn from(err: LocalError) -> Self {
        Self::Local(err)
    }
}

/// Use the same account, model, duplicate and billing rules for individual and imported choices.
pub(in crate::local) fn prepare_model(
    db: &EvaDb,
    tx: &Transaction<'_>,
    records: &[SharedProviderRecord],
    account_id: String,
    input: ModelInput,
) -> Result<(SavedModel, SharedProviderRecord), AddError> {
    let bad_model = || {
        LocalError::BadRequest(
            "Check the saved model name, model ID and effort for this account.".into(),
        )
    };
    let label = crate::model_connections::account_name(&input.label).map_err(|_| bad_model())?;
    let model = input.model.trim().to_owned();
    let reason = input.reasoning_effort.trim().to_ascii_lowercase();
    if !valid_model(&model)
        || db.secrets_vault.scrub_output(&model) != model
        || db.secrets_vault.scrub_output(&label) != label
    {
        return Err(bad_model().into());
    }
    let choice = SavedModel {
        id: format!("model-{}", Uuid::new_v4().simple()),
        account_id,
        label,
        model,
        reasoning_effort: effort(&reason).into(),
        created_at: now_iso(),
    };
    let mut sources = records.iter().filter(|r| r.id == choice.account_id);
    let account = sources
        .next()
        .ok_or_else(|| LocalError::NotFound("Account not found.".into()))?;
    if !account.can_add_model() || sources.next().is_some() {
        return Err(AddError::Conflict(
            "account_unavailable",
            "Choose an active API account.",
        ));
    }
    let model = choice.resolve(account).ok_or_else(bad_model)?;
    if !storage::unique_label(tx, &choice.label, records)? {
        return Err(AddError::Conflict(
            "duplicate_label",
            "Choose a name that isn’t already in use.",
        ));
    }
    if records.iter().any(|r| {
        r.account_id.as_ref().unwrap_or(&r.id) == &account.id
            && r.model == model.model
            && effort(&r.reasoning_effort) == model.reasoning_effort
    }) {
        return Err(AddError::Conflict(
            "duplicate_model",
            "This account already has that model and effort.",
        ));
    }
    Ok((choice, model))
}

pub(in crate::local) fn append_models(
    tx: &Transaction<'_>, actor: &str, additions: Vec<SavedModel>,
) -> Result<(), LocalError> {
    let mut choices: Vec<SavedModel> = read_setting(tx, MODELS)?;
    choices.extend(additions);
    write_setting(tx, MODELS, &choices, actor)
}

fn save(db: &EvaDb, actor: &str, account_id: String, input: ModelInput) -> Result<Value, AddError> {
    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = begin_edit(&mut conn)?;
    let (choice, model) = prepare_model(db, &tx, &all(&tx)?, account_id, input)?;
    append_models(&tx, actor, vec![choice])?;
    tx.commit().map_err(conflict)?;
    db.append_audit(actor, "model_preset_added", &model.id);
    Ok(
        json!({"ok":true,"id":model.id,"label":model.label,"model":model.model,
        "account_id":model.account_id,"reasoning_effort":model.reasoning_effort,
        "preset_id":shared_provider_preset_id(&model)}),
    )
}

pub(in crate::local) async fn add_model(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let actor = match owner(&s.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let Some(db) = s.db.clone() else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Model settings unavailable.",
        );
    };
    let Some(input) = serde_json::from_slice::<ModelInput>(&body)
        .ok()
        .filter(|_| body.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'{'))
    else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Provide only a name, model ID and effort.",
        );
    };
    match tokio::task::spawn_blocking(move || save(&db, &actor, id, input)).await {
        Ok(Ok(value)) => (StatusCode::CREATED, Json(value)).into_response(),
        Ok(Err(AddError::Local(e))) => local_err(e),
        Ok(Err(AddError::Conflict(code, message))) => err(StatusCode::CONFLICT, code, message),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Could not save this model.",
        ),
    }
}

pub(in crate::local) fn remove_model(
    tx: &Transaction<'_>,
    target: &str,
    actor: &str,
) -> Result<Option<SharedProviderRecord>, LocalError> {
    let mut choices: Vec<SavedModel> = read_setting(tx, MODELS)?;
    if choices.iter().any(|choice| choice.account_id == target) {
        return Err(LocalError::Conflict(MODELS_ATTACHED.into()));
    }
    let Some(pos) = choices.iter().position(|choice| choice.id == target) else {
        return Ok(None);
    };
    let record = all(tx)?
        .into_iter()
        .find(|rec| rec.id == target && rec.account_id.is_some())
        .ok_or_else(|| LocalError::Conflict("Check the account for this saved model.".into()))?;
    choices.remove(pos);
    write_setting(tx, MODELS, &choices, actor)?;
    Ok(Some(record))
}

fn patch_provider(
    db: &EvaDb,
    actor: &str,
    target_id: String,
    input: UpdateProviderInput,
) -> Result<Value, AddError> {
    let bad_input = || {
        LocalError::BadRequest(
            "Check the model ID, reasoning effort and name for this account.".into(),
        )
    };
    let target = target_id.trim();
    if target.is_empty() {
        return Err(LocalError::NotFound("Shared provider not found.".into()).into());
    }
    if crate::model_connections::managed_id(target) {
        return Err(AddError::Conflict(
            "managed_free_only",
            "OpenRouter Free accounts are fixed to free models. Add a full OpenRouter account in Models.",
        ));
    }
    let model = input.model.trim().to_owned();
    if !valid_model(&model) || db.secrets_vault.scrub_output(&model) != model {
        return Err(bad_input().into());
    }
    let next_label_req = match input.label {
        Some(raw) => {
            let name = crate::model_connections::account_name(&raw).map_err(|_| bad_input())?;
            if db.secrets_vault.scrub_output(&name) != name {
                return Err(bad_input().into());
            }
            Some(name)
        }
        None => None,
    };

    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = begin_edit(&mut conn)?;
    let mut providers: Vec<SharedProviderRecord> = read_setting(&tx, MODEL_ROUTER_PROVIDERS_KEY)?;
    let choices: Vec<SavedModel> = read_setting(&tx, MODELS)?;

    let Some(pos) = providers.iter().position(|p| p.id == target) else {
        if choices.iter().any(|c| c.id == target) {
            return Err(AddError::Conflict(
                "account_unavailable",
                "Choose the parent account to change its default model, or remove and re-add this saved model.",
            ));
        }
        return Err(LocalError::NotFound("Shared provider not found.".into()).into());
    };

    if !providers[pos].can_add_model() {
        return Err(AddError::Conflict(
            "account_unavailable",
            "Choose an active API account.",
        ));
    }

    let next_effort = match input.reasoning_effort {
        Some(raw) => {
            let clean = raw.trim().to_ascii_lowercase();
            effort(&clean).to_owned()
        }
        None => effort(&providers[pos].reasoning_effort).to_owned(),
    };

    let base = providers[pos].api_base();
    let provider_allowed = if providers[pos].provider == "openrouter" {
        if free_model(&model)
            && choices
                .iter()
                .any(|c| c.account_id == target && !free_model(&c.model))
        {
            return Err(AddError::Conflict(
                "paid_models_attached",
                "Remove paid saved models under this account before switching it to a free-only model.",
            ));
        }
        true
    } else if base == DEEPSEEK_API_BASE {
        matches!(model.as_str(), "deepseek-flash" | "deepseek-v4-pro")
            && matches!(next_effort.as_str(), "auto" | "low" | "high" | "max")
    } else if base == XAI_API_BASE {
        next_effort != "max"
    } else {
        next_effort == "auto" || !HOSTED_APIS.iter().any(|(_, _, url)| *url == base)
    };
    if !provider_allowed {
        return Err(bad_input().into());
    }

    if choices.iter().any(|c| {
        c.account_id == target
            && c.model == model
            && effort(&c.reasoning_effort) == next_effort
    }) {
        return Err(AddError::Conflict(
            "duplicate_model",
            "This account already has that model and effort.",
        ));
    }

    if let Some(ref new_label) = next_label_req {
        if !new_label.eq_ignore_ascii_case(&providers[pos].label)
            && new_label.to_lowercase() != providers[pos].label.to_lowercase()
        {
            let all_records = all(&tx)?;
            if !storage::unique_label(&tx, new_label, &all_records)? {
                return Err(AddError::Conflict(
                    "duplicate_label",
                    "Choose a name that isn’t already in use.",
                ));
            }
        }
    }

    let mut updated = providers[pos].clone();
    updated.model = model;
    updated.reasoning_effort = next_effort;
    if let Some(new_label) = next_label_req {
        updated.label = new_label;
    }
    if !updated.supported() {
        return Err(bad_input().into());
    }

    providers[pos] = updated.clone();
    write_setting(&tx, MODEL_ROUTER_PROVIDERS_KEY, &providers, actor)?;

    let mut map: HarnessDefaults = read_setting(&tx, HARNESS_DEFAULTS_KEY)?;
    let conn_id = updated.connection_id();
    let mut defaults_changed = false;
    if let Some(local) = map.get_mut("local") {
        for (harness, entry) in local.iter_mut() {
            if entry.default_account_id == conn_id {
                *entry = updated.defaults_for(harness);
                defaults_changed = true;
            }
        }
    }
    if defaults_changed {
        write_setting(&tx, HARNESS_DEFAULTS_KEY, &map, actor)?;
    }

    tx.commit().map_err(conflict)?;
    db.append_audit(
        actor,
        "model_router_provider_updated",
        &format!("id={}", updated.id),
    );
    Ok(json!({
        "ok": true,
        "id": updated.id,
        "connection_id": conn_id,
        "label": updated.label,
        "provider": updated.provider_name(),
        "model": updated.model,
        "reasoning_effort": updated.reasoning_effort,
        "preset_id": shared_provider_preset_id(&updated),
        "free_only": updated.provider == "openrouter" && free_model(&updated.model),
    }))
}

pub(in crate::local) async fn update_provider(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let actor = match owner(&s.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let Some(db) = s.db.clone() else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Model settings unavailable.",
        );
    };
    let Some(input) = serde_json::from_slice::<UpdateProviderInput>(&body)
        .ok()
        .filter(|_| body.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'{'))
    else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Provide only a model ID, optional reasoning effort, and optional label.",
        );
    };
    match tokio::task::spawn_blocking(move || patch_provider(&db, &actor, id, input)).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(AddError::Local(e))) => local_err(e),
        Ok(Err(AddError::Conflict(code, message))) => err(StatusCode::CONFLICT, code, message),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Could not update this provider.",
        ),
    }
}
