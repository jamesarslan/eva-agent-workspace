//! Catalog JSON validation and joining (`_check_*`, `_accepted`, `_join`, `parse_catalog`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use eva_recommend::{Backend, Evidence, KvPrecision, MemoryExtra, Status, TrialEvidence};
use serde_json::{Map, Value};

use crate::types::{
    Catalog, CatalogEntry, CatalogError, CatalogFile, CatalogMemoryModel, CatalogMeta,
    CatalogSettings, EngineArgsPolicy, FileRole, ToolCalling,
};
use crate::{CatalogFs, RealFs};

const ENGINES: &[&str] = &["llama.cpp", "Strata"];
const SIZING_KEYS: [&str; 5] = [
    "kv_kib_per_token",
    "kv_fixed_gib",
    "compute_gib",
    "compute_gib_metal",
    "token_overhead_bytes",
];

fn damaged(detail: impl Into<String>) -> CatalogError {
    CatalogError::Damaged {
        detail: detail.into(),
    }
}

fn check(ok: bool, detail: impl FnOnce() -> String) -> Result<(), CatalogError> {
    if ok {
        Ok(())
    } else {
        Err(damaged(detail()))
    }
}

fn as_num(value: Option<&Value>, low: f64) -> Option<f64> {
    let v = value?.as_f64()?;
    if v.is_finite() && v >= low {
        Some(v)
    } else {
        None
    }
}

fn as_int(value: Option<&Value>, low: u64) -> Option<u64> {
    // `serde_json::Value::as_u64` rejects booleans and floating-point values such as `32768.0`.
    let v = value?.as_u64()?;
    if v >= low {
        Some(v)
    } else {
        None
    }
}

fn as_nonempty_str(value: Option<&Value>, limit: usize) -> Option<&str> {
    let s = value?.as_str()?;
    if !s.trim().is_empty() && s.chars().count() <= limit {
        Some(s)
    } else {
        None
    }
}

/// `[a-z0-9][a-z0-9._-]{1,63}`
pub(crate) fn is_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    if !(2..=64).contains(&bytes.len()) {
        return false;
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    bytes[1..].iter().all(|b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
    })
}

/// `[A-Za-z0-9][\w.-]*/[\w.-]+` (ASCII word chars)
pub(crate) fn is_repo(s: &str) -> bool {
    let Some((owner, name)) = s.split_once('/') else {
        return false;
    };
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return false;
    }
    let owner_bytes = owner.as_bytes();
    if !owner_bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    let is_word_char = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-');
    owner_bytes[1..].iter().all(is_word_char) && name.as_bytes().iter().all(is_word_char)
}

/// `[0-9a-f]{40}`
pub(crate) fn is_revision(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `[0-9a-f]{64}`
fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `[A-Za-z0-9][A-Za-z0-9._-]*(/[A-Za-z0-9][A-Za-z0-9._-]*)*` and no `..`
pub(crate) fn is_file_path(s: &str) -> bool {
    if s.is_empty() || s.contains("..") {
        return false;
    }
    for segment in s.split('/') {
        let bytes = segment.as_bytes();
        if bytes.is_empty() || !bytes[0].is_ascii_alphanumeric() {
            return false;
        }
        if !bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return false;
        }
    }
    true
}

/// `results/[A-Za-z0-9._/-]+\.json` and no `..`
fn is_evidence_path(s: &str) -> bool {
    if s.contains("..") {
        return false;
    }
    let Some(rest) = s.strip_prefix("results/") else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".json") else {
        return false;
    };
    !stem.is_empty()
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
}

/// `[a-z]{2,10}`
fn is_thinking(s: &str) -> bool {
    (2..=10).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase())
}

/// `--[a-z][a-z0-9-]{1,30}`
fn is_flag(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("--") else {
        return false;
    };
    let bytes = rest.as_bytes();
    if !(2..=31).contains(&bytes.len()) {
        return false;
    }
    bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// `[A-Za-z0-9_.-]{1,24}`
fn is_flag_value(s: &str) -> bool {
    (1..=24).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn parse_role(s: &str) -> Option<FileRole> {
    match s {
        "weights" => Some(FileRole::Weights),
        "companion" => Some(FileRole::Companion),
        "lora" => Some(FileRole::Lora),
        "vision" => Some(FileRole::Vision),
        "draft" => Some(FileRole::Draft),
        _ => None,
    }
}

fn parse_backend(s: &str) -> Option<Backend> {
    match s {
        "cuda" => Some(Backend::Cuda),
        "vulkan" => Some(Backend::Vulkan),
        "metal" => Some(Backend::Metal),
        "cpu" => Some(Backend::Cpu),
        _ => None,
    }
}

fn parse_status(s: &str) -> Option<Status> {
    match s {
        "measured" => Some(Status::Measured),
        "suggested" => Some(Status::Suggested),
        _ => None,
    }
}

fn parse_tool_calling(s: &str) -> Option<ToolCalling> {
    match s {
        "good" => Some(ToolCalling::Good),
        "ok" => Some(ToolCalling::Ok),
        "weak" => Some(ToolCalling::Weak),
        "unknown" => Some(ToolCalling::Unknown),
        _ => None,
    }
}

fn parse_cache_type(s: &str) -> Option<KvPrecision> {
    match s {
        "f16" => Some(KvPrecision::F16),
        "q8_0" => Some(KvPrecision::Q8_0),
        "q4_0" => Some(KvPrecision::Q4_0),
        _ => None,
    }
}

fn file_name(file: &Map<String, Value>) -> String {
    let path = file["path"].as_str().unwrap_or("");
    if file.contains_key("repo") {
        path.rsplit('/').next().unwrap_or(path).to_string()
    } else {
        path.to_string()
    }
}

fn on_disk(fs: &dyn CatalogFs, root: Option<&Path>, rel: &str) -> bool {
    let Some(root) = root else {
        return false;
    };
    fs.is_file(&root.join(rel)).unwrap_or(false)
}

struct ParsedFamily {
    tier: bool,
    kv_kib_per_token: f64,
    kv_fixed_gib: f64,
    compute_gib: f64,
    compute_gib_metal: f64,
    token_overhead_bytes: f64,
}

struct ParsedModelFile {
    path: String,
    name: String,
    bytes: u64,
    sha256: Option<String>,
    role: FileRole,
    repo: Option<String>,
    revision: Option<String>,
    resident: bool,
}

struct ParsedModel {
    id: String,
    label: String,
    family: String,
    repo: String,
    revision: String,
    engine: String,
    licence: String,
    licence_note: String,
    files: Vec<ParsedModelFile>,
}

fn check_file(file: &Map<String, Value>, where_ctx: &str) -> Result<ParsedModelFile, CatalogError> {
    let path = file.get("path").and_then(Value::as_str);
    check(
        path.is_some_and(is_file_path),
        || format!("{where_ctx} file path is invalid"),
    )?;
    let path = path.unwrap().to_string();
    let file_ctx = format!("{where_ctx} {path}");

    let role = file
        .get("role")
        .and_then(Value::as_str)
        .and_then(parse_role);
    check(role.is_some(), || format!("{file_ctx} role is invalid"))?;
    let role = role.unwrap();

    let bytes = as_int(file.get("bytes"), 1);
    check(bytes.is_some(), || format!("{file_ctx} bytes is invalid"))?;
    let bytes = bytes.unwrap();

    let sha256 = match file.get("sha256") {
        None | Some(Value::Null) => {
            check(
                role == FileRole::Companion,
                || format!("{file_ctx} sha256 is required for non-companion files"),
            )?;
            None
        }
        Some(Value::String(s)) if is_sha256(s) => Some(s.clone()),
        _ => return Err(damaged(format!("{file_ctx} sha256 is invalid"))),
    };

    let has_repo = file.contains_key("repo");
    let has_rev = file.contains_key("revision");
    check(has_repo == has_rev, || {
        format!("{file_ctx} repo and revision must be given together")
    })?;
    let (repo, revision) = if has_repo {
        let r = file.get("repo").and_then(Value::as_str);
        let rev = file.get("revision").and_then(Value::as_str);
        check(
            r.is_some_and(is_repo) && rev.is_some_and(is_revision),
            || format!("{file_ctx} repo or revision is invalid"),
        )?;
        (Some(r.unwrap().to_string()), Some(rev.unwrap().to_string()))
    } else {
        (None, None)
    };

    let resident = match file.get("resident") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(damaged(format!("{file_ctx} resident must be a boolean"))),
    };

    Ok(ParsedModelFile {
        name: file_name(file),
        path,
        bytes,
        sha256,
        role,
        repo,
        revision,
        resident,
    })
}

fn check_model(
    model_val: &Value,
    sizing: &HashMap<String, ParsedFamily>,
    known: &HashMap<String, ParsedModel>,
) -> Result<ParsedModel, CatalogError> {
    let model = model_val
        .as_object()
        .ok_or_else(|| damaged("model id is missing or model is not an object"))?;
    let id = model.get("id").and_then(Value::as_str);
    check(
        id.is_some_and(|s| is_ident(s) && !known.contains_key(s)),
        || "model id is missing, invalid, or duplicate".to_string(),
    )?;
    let id = id.unwrap().to_string();
    let where_ctx = format!("model {id}");

    let label = as_nonempty_str(model.get("label"), 80)
        .ok_or_else(|| damaged(format!("{where_ctx} label is invalid")))?;
    let licence = as_nonempty_str(model.get("licence"), 80)
        .ok_or_else(|| damaged(format!("{where_ctx} licence is invalid")))?;

    let licence_note = match model.get("licence_note") {
        None => "",
        Some(Value::String(s)) if s.chars().count() <= 400 => s.as_str(),
        _ => return Err(damaged(format!("{where_ctx} licence_note is invalid"))),
    };

    let family = model
        .get("family")
        .and_then(Value::as_str)
        .filter(|f| sizing.contains_key(*f))
        .ok_or_else(|| damaged(format!("{where_ctx} family is invalid")))?;

    let repo = model
        .get("repo")
        .and_then(Value::as_str)
        .filter(|r| is_repo(r))
        .ok_or_else(|| damaged(format!("{where_ctx} repo is invalid")))?;

    let revision = model
        .get("revision")
        .and_then(Value::as_str)
        .filter(|r| is_revision(r))
        .ok_or_else(|| damaged(format!("{where_ctx} revision is invalid")))?;

    let engine = model
        .get("engine")
        .and_then(Value::as_str)
        .filter(|e| ENGINES.contains(e))
        .ok_or_else(|| damaged(format!("{where_ctx} engine is invalid")))?;

    let raw_files = model
        .get("files")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty() && arr.iter().all(Value::is_object))
        .ok_or_else(|| damaged(format!("{where_ctx} files is invalid")))?;

    let mut files = Vec::with_capacity(raw_files.len());
    for raw_file in raw_files {
        files.push(check_file(raw_file.as_object().unwrap(), &where_ctx)?);
    }

    check(
        files.iter().any(|f| f.role == FileRole::Weights),
        || format!("{where_ctx} weights file is missing"),
    )?;

    let mut seen_names = HashSet::with_capacity(files.len());
    for f in &files {
        check(
            seen_names.insert(f.name.as_str()),
            || format!("{where_ctx} has a duplicate file name"),
        )?;
    }

    Ok(ParsedModel {
        id,
        label: label.to_string(),
        family: family.to_string(),
        repo: repo.to_string(),
        revision: revision.to_string(),
        engine: engine.to_string(),
        licence: licence.to_string(),
        licence_note: licence_note.to_string(),
        files,
    })
}

fn check_args(
    args_val: Option<&Value>,
    engine: &str,
    where_ctx: &str,
) -> Result<(Vec<String>, Option<KvPrecision>), CatalogError> {
    let args = match args_val {
        None => return Ok((Vec::new(), None)),
        Some(Value::Array(arr)) => arr,
        Some(_) => return Err(damaged(format!("{where_ctx} engine_args is invalid"))),
    };

    check(
        args.len() <= 16 && args.len() % 2 == 0,
        || format!("{where_ctx} engine_args is invalid"),
    )?;

    let mut parsed = Vec::with_capacity(args.len());
    let mut flags: HashMap<&str, &str> = HashMap::with_capacity(args.len() / 2);

    for pair in args.chunks_exact(2) {
        let flag = pair[0].as_str().filter(|s| is_flag(s));
        let val = pair[1].as_str().filter(|s| is_flag_value(s));
        let (Some(flag), Some(val)) = (flag, val) else {
            return Err(damaged(format!("{where_ctx} engine_args is invalid")));
        };
        check(
            flags.insert(flag, val).is_none(),
            || format!("{where_ctx} engine_args has a repeated flag"),
        )?;
        parsed.push(flag.to_string());
        parsed.push(val.to_string());
    }

    check(
        engine == "llama.cpp" || parsed.is_empty(),
        || format!("{where_ctx} engine_args need llama.cpp"),
    )?;

    let cache_k = flags.get("--cache-type-k").copied();
    let cache_v = flags.get("--cache-type-v").copied();
    check(cache_k == cache_v, || {
        format!("{where_ctx} cache types must match")
    })?;

    let cache = match cache_k {
        None => None,
        Some(c) => Some(
            parse_cache_type(c)
                .ok_or_else(|| damaged(format!("{where_ctx} cache types is invalid")))?,
        ),
    };

    Ok((parsed, cache))
}

struct ParsedTrial {
    machine: String,
    peak_memory_gib: f64,
    context: u64,
    tool_call: String,
    file: Option<String>,
}

fn check_trial(trial_val: &Value, where_ctx: &str) -> Result<ParsedTrial, CatalogError> {
    let ctx = format!("{where_ctx} evidence");
    let trial = trial_val
        .as_object()
        .ok_or_else(|| damaged(format!("{ctx} must be an object")))?;

    let machine = as_nonempty_str(trial.get("machine"), 60)
        .ok_or_else(|| damaged(format!("{ctx} machine is invalid")))?;
    let peak_memory_gib = as_num(trial.get("peak_memory_gib"), 0.1)
        .ok_or_else(|| damaged(format!("{ctx} peak_memory_gib is invalid")))?;
    let context = as_int(trial.get("context"), 1024)
        .filter(|&c| c <= 1_048_576)
        .ok_or_else(|| damaged(format!("{ctx} context is invalid")))?;
    let tool_call = trial
        .get("tool_call")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "passed" | "failed"))
        .ok_or_else(|| damaged(format!("{ctx} tool_call is invalid")))?;

    let file = if let Some(file_val) = trial.get("file") {
        let s = file_val
            .as_str()
            .filter(|p| is_evidence_path(p))
            .ok_or_else(|| damaged(format!("{ctx} file is invalid")))?;
        Some(s.to_string())
    } else {
        None
    };

    Ok(ParsedTrial {
        machine: machine.to_string(),
        peak_memory_gib,
        context,
        tool_call: tool_call.to_string(),
        file,
    })
}

enum PickEvidence {
    None,
    MeasuredPath { path: String, measured_on: String },
    Trial(ParsedTrial),
}

struct ParsedPick {
    id: String,
    model_id: String,
    backends: Vec<Backend>,
    min_memory_gib: f64,
    rank: u32,
    status: Status,
    evidence: PickEvidence,
    tool_calling: ToolCalling,
    why: String,
    context: u64,
    kv: String,
    draft: bool,
    lora: bool,
    vision: bool,
    thinking: Option<String>,
    engine_args: Vec<String>,
    cache: Option<KvPrecision>,
    needs_engine_args: bool,
    extras: Vec<MemoryExtra>,
    need_gib: Option<f64>,
}

fn check_pick(
    pick_val: &Value,
    models: &HashMap<String, ParsedModel>,
    known: &HashSet<String>,
) -> Result<ParsedPick, CatalogError> {
    let pick = pick_val
        .as_object()
        .ok_or_else(|| damaged("pick id is missing or pick is not an object"))?;
    let id = pick.get("id").and_then(Value::as_str);
    check(
        id.is_some_and(|s| is_ident(s) && !known.contains(s)),
        || "pick id is missing, invalid, or duplicate".to_string(),
    )?;
    let id = id.unwrap().to_string();
    let where_ctx = format!("pick {id}");

    let model_id = pick
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| models.contains_key(*m))
        .ok_or_else(|| damaged(format!("{where_ctx} model is invalid")))?;
    let model = &models[model_id];

    let raw_backends = pick
        .get("backends")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| damaged(format!("{where_ctx} backends is invalid")))?;

    let mut backends = Vec::with_capacity(raw_backends.len());
    let mut seen_backends = HashSet::with_capacity(raw_backends.len());
    for b in raw_backends {
        let parsed = b
            .as_str()
            .and_then(parse_backend)
            .ok_or_else(|| damaged(format!("{where_ctx} backends is invalid")))?;
        check(
            seen_backends.insert(parsed),
            || format!("{where_ctx} backends has a duplicate"),
        )?;
        backends.push(parsed);
    }

    check(
        model.engine != "Strata" || backends == [Backend::Cuda],
        || format!("{where_ctx} Strata runs on cuda only"),
    )?;

    let min_memory_gib = as_num(pick.get("min_memory_gib"), 0.0)
        .filter(|&v| v <= 4096.0)
        .ok_or_else(|| damaged(format!("{where_ctx} min_memory_gib is invalid")))?;

    let rank = as_int(pick.get("rank"), 1)
        .and_then(|r| u32::try_from(r).ok())
        .ok_or_else(|| damaged(format!("{where_ctx} rank is invalid")))?;

    let status = pick
        .get("status")
        .and_then(Value::as_str)
        .and_then(parse_status)
        .ok_or_else(|| damaged(format!("{where_ctx} status is invalid")))?;

    let evidence = if status == Status::Measured {
        let ev_path = pick
            .get("evidence")
            .and_then(Value::as_str)
            .filter(|p| is_evidence_path(p))
            .ok_or_else(|| damaged(format!("{where_ctx} evidence is invalid")))?;
        let measured_on = as_nonempty_str(pick.get("measured_on"), 120)
            .ok_or_else(|| damaged(format!("{where_ctx} measured_on is invalid")))?;
        PickEvidence::MeasuredPath {
            path: ev_path.to_string(),
            measured_on: measured_on.to_string(),
        }
    } else {
        match pick.get("evidence") {
            None | Some(Value::String(_)) => PickEvidence::None,
            Some(other) => PickEvidence::Trial(check_trial(other, &where_ctx)?),
        }
    };

    let tool_calling = pick
        .get("tool_calling")
        .and_then(Value::as_str)
        .and_then(parse_tool_calling)
        .ok_or_else(|| damaged(format!("{where_ctx} tool_calling is invalid")))?;

    let why = as_nonempty_str(pick.get("why"), 240)
        .ok_or_else(|| damaged(format!("{where_ctx} why is invalid")))?;

    let settings = pick
        .get("settings")
        .and_then(Value::as_object)
        .ok_or_else(|| damaged(format!("{where_ctx} settings is invalid")))?;

    let context = as_int(settings.get("context"), 1024)
        .filter(|&c| c <= 1_048_576)
        .ok_or_else(|| damaged(format!("{where_ctx} context is invalid")))?;

    let kv = match settings.get("kv") {
        None => "auto",
        Some(Value::String(s)) if matches!(s.as_str(), "auto" | "fp8") => s.as_str(),
        _ => return Err(damaged(format!("{where_ctx} kv is invalid"))),
    };

    let read_switch = |key: &str| -> Result<bool, CatalogError> {
        match settings.get(key) {
            None => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(damaged(format!("{where_ctx} draft, lora or vision is invalid"))),
        }
    };
    let draft = read_switch("draft")?;
    let lora = read_switch("lora")?;
    let vision = read_switch("vision")?;

    let thinking = match settings.get("thinking") {
        None => None,
        Some(Value::String(s)) if is_thinking(s) => Some(s.clone()),
        _ => return Err(damaged(format!("{where_ctx} thinking is invalid"))),
    };

    check(
        !settings.contains_key("engine") && !settings.contains_key("model"),
        || format!("{where_ctx} settings may not name an engine or a model"),
    )?;

    let (engine_args, cache) = check_args(settings.get("engine_args"), &model.engine, &where_ctx)?;

    let needs_engine_args = match pick.get("needs_engine_args") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(damaged(format!("{where_ctx} needs_engine_args is invalid"))),
    };

    let mut extras = Vec::new();
    if let Some(extras_val) = pick.get("extras") {
        let arr = extras_val
            .as_array()
            .ok_or_else(|| damaged(format!("{where_ctx} extras is invalid")))?;
        for item in arr {
            let obj = item
                .as_object()
                .ok_or_else(|| damaged(format!("{where_ctx} extras is invalid")))?;
            let label = as_nonempty_str(obj.get("label"), 60)
                .ok_or_else(|| damaged(format!("{where_ctx} extras is invalid")))?;
            let gib = as_num(obj.get("gib"), 0.0)
                .ok_or_else(|| damaged(format!("{where_ctx} extras is invalid")))?;
            extras.push(MemoryExtra {
                label: label.trim().to_string(),
                gib,
            });
        }
    }

    let need_gib = if let Some(val) = pick.get("need_gib") {
        let n = as_num(Some(val), 0.1)
            .ok_or_else(|| damaged(format!("{where_ctx} need_gib is invalid")))?;
        Some(n)
    } else {
        None
    };

    Ok(ParsedPick {
        id,
        model_id: model_id.to_string(),
        backends,
        min_memory_gib,
        rank,
        status,
        evidence,
        tool_calling,
        why: why.to_string(),
        context,
        kv: kv.to_string(),
        draft,
        lora,
        vision,
        thinking,
        engine_args,
        cache,
        needs_engine_args,
        extras,
        need_gib,
    })
}

fn join_pick(
    pick: ParsedPick,
    model: &ParsedModel,
    family: &ParsedFamily,
    evidence_root: Option<&Path>,
    policy: &EngineArgsPolicy<'_>,
    fs: &dyn CatalogFs,
) -> Option<CatalogEntry> {
    let mut cache = pick.cache;
    let engine_args = if !pick.engine_args.is_empty() && policy.accepts(&pick.engine_args) {
        Some(pick.engine_args)
    } else if !pick.engine_args.is_empty() {
        if pick.needs_engine_args {
            return None;
        }
        cache = None;
        None
    } else {
        None
    };

    let settings = CatalogSettings {
        engine: model.engine.clone(),
        kv: pick.kv,
        draft: pick.draft,
        lora: pick.lora,
        vision: pick.vision,
        context: pick.context,
        thinking: pick.thinking,
        engine_args,
    };

    let kv = if model.engine == "Strata" {
        if settings.kv == "fp8" {
            KvPrecision::Fp8
        } else {
            KvPrecision::F16
        }
    } else {
        cache.unwrap_or(if settings.lora {
            KvPrecision::Q8_0
        } else {
            KvPrecision::F16
        })
    };

    let listed: Vec<CatalogFile> = model
        .files
        .iter()
        .map(|f| CatalogFile {
            repo: f.repo.clone().unwrap_or_else(|| model.repo.clone()),
            revision: f.revision.clone().unwrap_or_else(|| model.revision.clone()),
            path: f.path.clone(),
            name: f.name.clone(),
            bytes: f.bytes,
            sha256: f.sha256.clone(),
            role: f.role,
        })
        .collect();

    let files: Vec<CatalogFile> = listed
        .iter()
        .filter(|f| match f.role {
            FileRole::Weights | FileRole::Companion => true,
            FileRole::Lora => settings.lora,
            FileRole::Vision => settings.vision,
            FileRole::Draft => settings.draft,
        })
        .cloned()
        .collect();

    let drafter: Vec<CatalogFile> = listed
        .into_iter()
        .filter(|f| f.role == FileRole::Draft)
        .collect();

    let memory_model = if let Some(need_gib) = pick.need_gib {
        CatalogMemoryModel::Measured { need_gib }
    } else if family.tier {
        CatalogMemoryModel::Tier
    } else {
        CatalogMemoryModel::Formula {
            kv_kib_per_token: family.kv_kib_per_token,
            kv_fixed_gib: family.kv_fixed_gib,
            compute_gib: family.compute_gib,
            compute_gib_metal: family.compute_gib_metal,
            token_overhead_bytes: family.token_overhead_bytes,
        }
    };

    let (status, evidence, measured_on) = match pick.evidence {
        PickEvidence::MeasuredPath { path, measured_on } => {
            if on_disk(fs, evidence_root, &path) {
                (
                    Status::Measured,
                    Some(Evidence::Path(path)),
                    Some(measured_on.trim().to_string()),
                )
            } else {
                (Status::Suggested, None, None)
            }
        }
        PickEvidence::Trial(trial) => {
            let file = trial
                .file
                .filter(|f| on_disk(fs, evidence_root, f));
            (
                pick.status,
                Some(Evidence::Trial(TrialEvidence {
                    machine: Some(trial.machine.trim().to_string()),
                    peak_memory_gib: Some(trial.peak_memory_gib),
                    context: Some(trial.context),
                    tool_call: Some(trial.tool_call),
                    file,
                })),
                None,
            )
        }
        PickEvidence::None => (pick.status, None, None),
    };

    let download_bytes = files.iter().map(|f| f.bytes).sum();
    let resident_bytes = model
        .files
        .iter()
        .filter(|f| f.role == FileRole::Weights && f.resident)
        .map(|f| f.bytes)
        .sum();
    let lora_bytes = files
        .iter()
        .filter(|f| f.role == FileRole::Lora)
        .map(|f| f.bytes)
        .sum();

    Some(CatalogEntry {
        id: pick.id,
        model: model.id.clone(),
        label: model.label.trim().to_string(),
        repo: model.repo.clone(),
        revision: model.revision.clone(),
        engine: model.engine.clone(),
        licence: model.licence.trim().to_string(),
        licence_note: model.licence_note.trim().to_string(),
        backends: pick.backends,
        min_memory_gib: pick.min_memory_gib,
        rank: pick.rank,
        status,
        tool_calling: pick.tool_calling,
        why: pick.why.trim().to_string(),
        settings,
        kv,
        extras: pick.extras,
        files,
        download_bytes,
        resident_bytes,
        lora_bytes,
        memory_model,
        drafter,
        evidence,
        measured_on,
    })
}

/// Validate parsed catalog JSON using the real filesystem for evidence checks.
pub fn parse_catalog(
    data: &Value,
    evidence_root: Option<&Path>,
    policy: EngineArgsPolicy<'_>,
) -> Result<Catalog, CatalogError> {
    parse_catalog_with_fs(data, evidence_root, policy, &RealFs)
}

/// Validate parsed catalog JSON using a custom [`CatalogFs`] for evidence checks.
pub fn parse_catalog_with_fs(
    data: &Value,
    evidence_root: Option<&Path>,
    policy: EngineArgsPolicy<'_>,
    fs: &dyn CatalogFs,
) -> Result<Catalog, CatalogError> {
    let root_obj = data
        .as_object()
        .ok_or_else(|| damaged("schema must be 1"))?;
    check(
        root_obj.get("schema").and_then(Value::as_u64) == Some(1),
        || "schema must be 1".to_string(),
    )?;

    let families_obj = root_obj
        .get("families")
        .and_then(Value::as_object)
        .ok_or_else(|| damaged("families must be an object"))?;
    let models_arr = root_obj
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| damaged("models and picks must be lists"))?;
    let picks_arr = root_obj
        .get("picks")
        .and_then(Value::as_array)
        .ok_or_else(|| damaged("models and picks must be lists"))?;

    let mut sizing = HashMap::with_capacity(families_obj.len());
    for (name, family_val) in families_obj {
        let fam = family_val
            .as_object()
            .ok_or_else(|| damaged(format!("family {name} must be an object")))?;
        if fam.get("sizing").and_then(Value::as_str) == Some("tier") {
            sizing.insert(
                name.clone(),
                ParsedFamily {
                    tier: true,
                    kv_kib_per_token: 0.0,
                    kv_fixed_gib: 0.0,
                    compute_gib: 0.0,
                    compute_gib_metal: 0.0,
                    token_overhead_bytes: 0.0,
                },
            );
        } else {
            let mut vals = [0.0_f64; 5];
            for (i, key) in SIZING_KEYS.iter().enumerate() {
                vals[i] = as_num(fam.get(*key), 0.0)
                    .ok_or_else(|| damaged(format!("family {name} {key} is invalid")))?;
            }
            sizing.insert(
                name.clone(),
                ParsedFamily {
                    tier: false,
                    kv_kib_per_token: vals[0],
                    kv_fixed_gib: vals[1],
                    compute_gib: vals[2],
                    compute_gib_metal: vals[3],
                    token_overhead_bytes: vals[4],
                },
            );
        }
    }

    let mut models = HashMap::with_capacity(models_arr.len());
    for model_val in models_arr {
        let model = check_model(model_val, &sizing, &models)?;
        models.insert(model.id.clone(), model);
    }

    let mut entries = Vec::with_capacity(picks_arr.len());
    let mut known_picks = HashSet::with_capacity(picks_arr.len());
    for pick_val in picks_arr {
        let pick = check_pick(pick_val, &models, &known_picks)?;
        known_picks.insert(pick.id.clone());
        let model = &models[&pick.model_id];
        let family = &sizing[&model.family];
        if let Some(entry) = join_pick(pick, model, family, evidence_root, &policy, fs) {
            entries.push(entry);
        }
    }

    let updated = root_obj
        .get("updated")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let engine_build = root_obj
        .get("engine_build")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    Ok(Catalog {
        meta: CatalogMeta {
            schema: 1,
            updated,
            engine_build,
        },
        entries,
    })
}
