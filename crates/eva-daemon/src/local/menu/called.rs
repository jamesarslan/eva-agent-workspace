//! One name for a model everywhere: the one that its row on the Models page and in the menu shows.
//! It goes on the lanes of a message, so the line under an answer, the steps and the notes that say
//! what failed use it too.
use super::*;

/// "gemini-4-neon" is an ID, "Gemini 4 Neon" is a name. The page writes them in the same way.
pub(super) fn readable(id: &str) -> String {
    if id.contains(char::is_whitespace) {
        return id.to_string();
    }
    let id = id.rsplit('/').next().unwrap_or(id).split(':').next().unwrap_or_default();
    let mut name = String::new();
    for part in id.split(['-', '_']).filter(|part| !part.is_empty()) {
        let (big, digits) = (part.to_uppercase(), part.chars().take_while(char::is_ascii_digit).count());
        if digits == 1 && name.ends_with(|c: char| c.is_ascii_digit()) {
            name.push('.');
        } else if !name.is_empty() {
            name.push(if name == "GPT" { '-' } else { ' ' });
        }
        let size = digits > 0 && &big[digits..] == "B";
        if size || ["GPT", "GLM", "OSS"].iter().any(|word| big.starts_with(word)) {
            name.push_str(&big);
        } else {
            name.extend(part.chars().take(1).flat_map(char::to_uppercase).chain(part.chars().skip(1)));
        }
    }
    name
}

/// What the service or the vendor's program calls this model, when it said so.
fn said(db: &EvaDb, lane: &Lane, model: &str) -> Option<String> {
    let name = |list: &[Listed]| list.iter().find(|m| m.id == model).map(|m| m.name.clone());
    if let LaneKind::Codex { .. } = lane.kind {
        return lists::learned(&db.data_dir(), "chatgpt").remove(model).map(|m| m.name);
    }
    if let LaneKind::ChatGpt { .. } = lane.kind {
        return Some(readable(model));
    }
    name(&store::lists(&db.open_conn().ok()?).ok()?.remove(&account_id(db, &lane.id)?)?.models)
}

/// The account on the Models page that this name in the order belongs to. None for a model of the
/// settings file.
pub(crate) fn account_id(db: &EvaDb, id: &str) -> Option<String> {
    if let Some(rec) = shareable_providers(db).into_iter().find(|p| p.connection_id() == id) {
        return Some(rec.account_id.map_or_else(|| id.to_owned(), |root| format!("shared:{root}")));
    }
    let sign_in = id.split('/').next().unwrap_or(id);
    crate::agent_profiles::lent::names_sign_in(sign_in)
        .then(|| if sign_in == crate::agent_profiles::lent::USUAL { format!("host:{sign_in}") } else { sign_in.to_owned() })
}

/// What a person does about an account that did not answer because of `why`: `key`, `sign_in`, or
/// `account` for a look at it. Nothing when only time helps.
pub(crate) fn repair(account: &str, why: &str) -> Option<&'static str> {
    match crate::model_connections::repair(why).or_else(|| crate::agent_profiles::repair(why))? {
        "key" if crate::model_connections::managed_id(account) => Some("sign_in"),
        fix => Some(fix),
    }
}

/// The name of the model that this name in the order stands for, also when its account is not ready.
pub(crate) fn account_model(cfg: &EvaConfig, db: &EvaDb, id: &str) -> String {
    match stand_ins::account_lane(cfg, db, id) {
        Some(lane) => model_name(db, &lane),
        None => crate::agent_profiles::label(db, id.split('/').next().unwrap_or(id)).unwrap_or_else(|| "The default model".into()),
    }
}

/// The ID of the model behind a lane. Empty for a program, and when an account takes its own choice.
fn model_of(lane: &Lane) -> &str {
    match &lane.kind {
        LaneKind::OpenAi { model, .. }
        | LaneKind::Vertex { model, .. }
        | LaneKind::Codex { model, .. }
        | LaneKind::ChatGpt { model, .. } => model,
        LaneKind::Cli { .. } => "",
    }
}

/// The name of the model behind a lane of the settings file.
pub(crate) fn lane_name(lane: &Lane) -> String {
    match model_of(lane) {
        "" => lane.display_label(&lane.id).to_string(),
        model => readable(model),
    }
}

/// The name of the model behind any lane.
pub(crate) fn model_name(db: &EvaDb, lane: &Lane) -> String {
    let model = model_of(lane);
    let named = if model.is_empty() { None } else { said(db, lane, model) };
    named.filter(|name| !name.is_empty()).unwrap_or_else(|| lane_name(lane))
}

/// Give the lanes of a message the names that a person knows. Two accounts can offer the same model,
/// so those say whose it is.
pub(crate) fn name_lanes(db: &EvaDb, lanes: &mut [Lane]) {
    let accounts: Vec<String> = lanes.iter().map(|lane| lane.display_label(&lane.id).to_string()).collect();
    for lane in lanes.iter_mut() {
        lane.label = model_name(db, lane);
    }
    let names: Vec<String> = lanes.iter().map(|lane| lane.label.clone()).collect();
    for (at, lane) in lanes.iter_mut().enumerate() {
        if names.iter().enumerate().any(|(other, name)| other != at && *name == names[at]) && accounts[at] != names[at] {
            lane.label = format!("{} ({})", names[at], accounts[at]);
        }
    }
}
