//! Discover models, add OMP presets and move a setup between installs.

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;
use serde_json::Value;

use crate::daemon_client::{DaemonClient, DaemonError};
use crate::{emit_error, out_line, print_json, Style};

mod package;

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum PresetAction {
    /// List discovered OMP presets, FreeHand connections, Claude/Codex/Local presets, and OS sandbox status.
    #[command(alias = "ls")]
    List,
    /// Add a named OMP preset to config.yml without changing the current model.
    Add {
        name: String,
        /// A provider/model selector, such as openrouter/vendor/model.
        model: String,
        /// Assign another OMP role. Repeat for each role, e.g. --role plan=vendor/large:high --role task=vendor/fast.
        /// OMP plan mode can keep the main model in Eva Work even with a plan role.
        #[arg(long = "role", value_name = "ROLE=PROVIDER/MODEL")]
        roles: Vec<String>,
        #[arg(long, value_parser = ["off","minimal","low","medium","high","xhigh","max","auto"])]
        thinking: Option<String>,
    },
    /// Save a new JSON file with model choices and setup names. Credentials stay here.
    Export { file: PathBuf },
    /// Preview a setup package. Existing presets and accounts are preserved.
    Import {
        file: PathBuf,
        /// Add missing presets and fill unset defaults after validating the package.
        #[arg(long)]
        apply: bool,
    },
}

/// Minimal API seam for `eva preset` so tests can inject canned responses without a daemon.
pub(crate) trait PresetApi {
    fn get(&self, path: &str) -> Result<Value, DaemonError>;
    fn post(&self, path: &str, body: &Value) -> Result<Value, DaemonError>;
}

struct RealPresetApi;

impl PresetApi for RealPresetApi {
    fn get(&self, path: &str) -> Result<Value, DaemonError> {
        DaemonClient::connect_local()?.get_json(path)
    }
    fn post(&self, path: &str, body: &Value) -> Result<Value, DaemonError> {
        DaemonClient::connect_local()?.post_json(path, body)
    }
}

pub(crate) fn run_preset(
    action: Option<PresetAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let api = RealPresetApi;
    run_preset_with(&api, action.unwrap_or(PresetAction::List), json, style)
}

pub(crate) fn run_preset_with(
    api: &dyn PresetApi,
    action: PresetAction,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    match action {
        PresetAction::List => cmd_list(api, json, style),
        PresetAction::Add { name, model, roles, thinking } => package::add(api, name, model, roles, thinking, json),
        PresetAction::Export { file } => package::export(api, &file, json),
        PresetAction::Import { file, apply } => package::import(api, &file, apply, json),
    }
}

#[derive(Debug, Clone)]
struct PresetRow {
    key: String,
    name: String,
    source: String,
    harnesses: String,
    ready: Option<bool>,
    details: String,
    active: bool,
}

fn str_field<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn bool_field(obj: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_bool))
}

fn string_list_field(obj: &Value, keys: &[&str]) -> Vec<String> {
    for key in keys {
        if let Some(arr) = obj.get(*key).and_then(Value::as_array) {
            let items: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            if !items.is_empty() {
                return items;
            }
        }
    }
    Vec::new()
}

fn extract_row(item: &Value, default_source: Option<&str>, active_conn: Option<&str>) -> Option<PresetRow> {
    let name_raw = str_field(item, &["name", "id", "label"])?;
    let id_for_match = str_field(item, &["id", "name", "label"]).unwrap_or(name_raw);
    let label = str_field(item, &["label", "name", "id"]).unwrap_or(name_raw);
    let source_raw = str_field(item, &["source", "kind", "provider"])
        .or(default_source)
        .unwrap_or("preset");
    let source = match source_raw {
        "omp_config" => "omp".to_string(),
        "freehand_config" => "freehand".to_string(),
        other => other.to_string(),
    };

    let mut harnesses = string_list_field(
        item,
        &["harness_compat", "harnesses", "compatible_harnesses", "compat"],
    );
    if harnesses.is_empty() {
        if let Some(single) = str_field(item, &["harness"]) {
            harnesses.push(single.to_string());
        } else if let Some(src) = default_source {
            harnesses.push(src.to_string());
        }
    }
    let harnesses_str = if harnesses.is_empty() {
        "-".to_string()
    } else {
        harnesses.join(", ")
    };

    let ready = bool_field(item, &["ready", "available", "installed"]);
    let active = bool_field(item, &["active", "is_active"]).unwrap_or(false)
        || active_conn.is_some_and(|a| {
            a.eq_ignore_ascii_case(name_raw) || a.eq_ignore_ascii_case(id_for_match)
        });

    let mut detail_parts: Vec<String> = Vec::new();
    if let Some(provider) = str_field(item, &["provider"]) {
        if !provider.eq_ignore_ascii_case(&source) {
            detail_parts.push(provider.to_string());
        }
    }
    if let Some(model) = str_field(item, &["model", "default_model", "model_role"]) {
        detail_parts.push(model.to_string());
    }
    if let Some(thinking) = str_field(item, &["thinking_level", "thinking"]) {
        detail_parts.push(format!("thinking: {thinking}"));
    }
    if let Some(auth) = str_field(item, &["auth", "auth_kind"]) {
        detail_parts.push(format!("auth: {auth}"));
    }
    if let Some(reason) = str_field(item, &["reason", "status_detail", "detail", "note"]) {
        detail_parts.push(reason.to_string());
    }

    let name = if label != name_raw && !label.eq_ignore_ascii_case(name_raw) {
        format!("{name_raw} ({label})")
    } else {
        name_raw.to_string()
    };

    Some(PresetRow {
        key: format!(
            "{}:{}",
            harnesses_str.to_ascii_lowercase(),
            name_raw.to_ascii_lowercase()
        ),
        name,
        source,
        harnesses: harnesses_str,
        ready,
        details: detail_parts.join(" | "),
        active,
    })
}

fn collect_rows(body: &Value) -> Vec<PresetRow> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let active_conn = str_field(body, &["active_freehand_connection", "active_connection"])
        .or_else(|| {
            body.get("freehand")
                .and_then(|f| str_field(f, &["active_connection", "active"]))
        });

    let mut push_from = |arr: Option<&Vec<Value>>, default_source: Option<&str>| {
        if let Some(items) = arr {
            for item in items {
                if let Some(row) = extract_row(item, default_source, active_conn) {
                    if seen.insert(row.key.clone()) {
                        rows.push(row);
                    }
                }
            }
        }
    };

    // Prefer the canonical unified `presets` array when present and non-empty so nested
    // `freehand.connections` / `omp.presets` summaries are never duplicated.
    if let Some(unified) = body.get("presets").and_then(Value::as_array) {
        if !unified.is_empty() {
            push_from(Some(unified), None);
            if body["omp"]["config_found"] == false {
                // OMP starts without settings, but may have no model to answer with.
                for row in rows.iter_mut().filter(|r| r.key == "omp:default" && r.ready == Some(true)) {
                    row.ready = None;
                    row.details = "OMP is installed, but has no settings yet. It may need a sign-in or a model first.".into();
                }
            }
            return rows;
        }
    }

    push_from(
        body.get("omp_presets")
            .or_else(|| body.get("omp").and_then(|o| o.get("presets")))
            .and_then(Value::as_array),
        Some("omp"),
    );
    push_from(
        body.get("freehand_connections")
            .or_else(|| body.get("connections"))
            .or_else(|| body.get("freehand").and_then(|f| f.get("connections")))
            .and_then(Value::as_array),
        Some("freehand"),
    );
    push_from(body.get("builtin_presets").and_then(Value::as_array), None);

    rows
}

fn render_preset_list(body: &Value, style: &Style) -> Vec<String> {
    let mut lines = Vec::new();
    let rows = collect_rows(body);

    if rows.is_empty() {
        lines.push("No presets discovered yet.".to_string());
    } else {
        let formatted_names: Vec<String> = rows
            .iter()
            .map(|r| {
                if r.active {
                    format!("{} [active]", r.name)
                } else {
                    r.name.clone()
                }
            })
            .collect();

        let status_labels: Vec<(&'static str, String)> = rows
            .iter()
            .map(|r| match r.ready {
                Some(true) => ("ready", style.green("ready")),
                Some(false) => ("not ready", style.yellow("not ready")),
                None => ("unknown", style.dim("unknown")),
            })
            .collect();

        let w_name = formatted_names
            .iter()
            .map(|s| s.len())
            .max()
            .unwrap_or(6)
            .max(6);
        let w_src = rows
            .iter()
            .map(|r| r.source.len())
            .max()
            .unwrap_or(6)
            .max(6);
        let w_har = rows
            .iter()
            .map(|r| r.harnesses.len())
            .max()
            .unwrap_or(7)
            .max(7);
        let w_st = status_labels
            .iter()
            .map(|(raw, _)| raw.len())
            .max()
            .unwrap_or(6)
            .max(6);

        lines.push(format!(
            "{:<w_name$}  {:<w_src$}  {:<w_har$}  {:<w_st$}  {}",
            "PRESET", "SOURCE", "HARNESS", "STATUS", "DETAILS"
        ));
        for ((row, disp_name), (raw_st, styled_st)) in
            rows.iter().zip(formatted_names.iter()).zip(status_labels.iter())
        {
            let pad_st = " ".repeat(w_st.saturating_sub(raw_st.len()));
            let details = if row.details.is_empty() {
                "-".to_string()
            } else {
                row.details.clone()
            };
            lines.push(format!(
                "{:<w_name$}  {:<w_src$}  {:<w_har$}  {styled_st}{pad_st}  {details}",
                disp_name, row.source, row.harnesses
            ));
        }
    }

    if let Some(omp) = body
        .get("omp_capabilities")
        .or_else(|| body.get("omp"))
        .filter(|v| v.is_object())
    {
        let installed = bool_field(omp, &["installed", "available"]).unwrap_or(true);
        if !installed {
            lines.push(String::new());
            lines.push(format!("OMP: {}", style.dim("not installed")));
        } else {
            let mut caps = Vec::new();
            if bool_field(omp, &["supports_rpc_ui", "rpc_ui"]).unwrap_or(false) {
                caps.push("rpc-ui");
            }
            if bool_field(omp, &["supports_preset", "preset"]).unwrap_or(false) {
                caps.push("preset");
            }
            if bool_field(omp, &["supports_advisor", "advisor"]).unwrap_or(false) {
                caps.push("advisor");
            }
            let ver = str_field(omp, &["version"]).unwrap_or("");
            let caps_text = if caps.is_empty() {
                "basic".to_string()
            } else {
                caps.join(", ")
            };
            lines.push(String::new());
            if ver.is_empty() {
                lines.push(format!("OMP capabilities: {caps_text}"));
            } else {
                lines.push(format!("OMP ({ver}) capabilities: {caps_text}"));
            }
        }
    }

    if let Some(sandbox) = body.get("sandbox").filter(|v| v.is_object()) {
        let available = bool_field(sandbox, &["available"]).unwrap_or(false);
        let backend = str_field(sandbox, &["backend"]).unwrap_or("unavailable");
        let reason = str_field(sandbox, &["reason"]).unwrap_or("");
        let status = if available {
            style.green("available")
        } else {
            style.yellow("unavailable")
        };
        lines.push(String::new());
        if reason.is_empty() {
            lines.push(format!("OS sandbox: {status} (backend: {backend})"));
        } else {
            lines.push(format!(
                "OS sandbox: {status} (backend: {backend}) - {reason}"
            ));
        }
    }

    lines
}

fn cmd_list(api: &dyn PresetApi, json: bool, style: &Style) -> io::Result<ExitCode> {
    let body = match api.get("/api/local/presets") {
        Ok(b) => b,
        Err(DaemonError::NotFound { .. }) => {
            return emit_error(
                "Eva's daemon does not support presets yet. Update Eva and restart the daemon.",
                json,
                1,
            );
        }
        Err(err) => return emit_error(&err.user_message(), json, 1),
    };

    if json {
        return print_json(&body);
    }

    for line in render_preset_list(&body, style) {
        out_line(&line)?;
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct StubPresetApi {
        response: Result<Value, DaemonError>,
    }

    impl PresetApi for StubPresetApi {
        fn get(&self, path: &str) -> Result<Value, DaemonError> {
            assert_eq!(path, "/api/local/presets");
            self.response.clone()
        }
        fn post(&self, _: &str, _: &Value) -> Result<Value, DaemonError> {
            panic!("listing presets must never write")
        }
    }

    #[test]
    fn renders_unified_presets_table_omp_caps_and_sandbox() {
        let doc = json!({
            "presets": [
                {
                    "id": "vertex-fast",
                    "label": "Vertex Fast",
                    "source": "omp",
                    "harness_compat": ["omp"],
                    "model": "gemini-flash",
                    "thinking_level": "medium",
                    "ready": true
                },
                {
                    "id": "chatgpt",
                    "label": "ChatGPT",
                    "source": "freehand",
                    "provider": "openai-responses",
                    "model": "gpt-6.1-sol",
                    "auth_kind": "chatgpt",
                    "harness_compat": ["freehand"],
                    "ready": true,
                    "active": true
                },
                {
                    "id": "claude-default",
                    "source": "claude",
                    "harness_compat": ["claude"],
                    "ready": false,
                    "reason": "Run `claude login` first"
                },
                {
                    "id": "codex-default",
                    "source": "codex",
                    "harness_compat": ["codex"],
                    "ready": true
                },
                {
                    "id": "local",
                    "source": "local",
                    "harness_compat": ["omp", "eva"],
                    "model": "qwen-local",
                    "ready": true
                }
            ],
            "omp_capabilities": {
                "installed": true,
                "version": "19.4.9",
                "supports_rpc_ui": true,
                "supports_preset": true,
                "supports_advisor": true
            },
            "sandbox": {
                "available": true,
                "backend": "bubblewrap",
                "reason": "bwrap ready"
            }
        });

        let lines = render_preset_list(&doc, &Style::plain());
        let joined = lines.join("\n");
        assert!(joined.contains("PRESET"), "{joined}");
        assert!(joined.contains("vertex-fast (Vertex Fast)"), "{joined}");
        assert!(joined.contains("chatgpt [active]"), "{joined}");
        assert!(joined.contains("claude-default"), "{joined}");
        assert!(joined.contains("not ready"), "{joined}");
        assert!(joined.contains("Run `claude login` first"), "{joined}");
        assert!(joined.contains("codex-default"), "{joined}");
        assert!(joined.contains("omp, eva"), "{joined}");
        assert!(joined.contains("OMP (19.4.9) capabilities: rpc-ui, preset, advisor"), "{joined}");
        assert!(joined.contains("OS sandbox: available (backend: bubblewrap) - bwrap ready"), "{joined}");
    }

    #[test]
    fn renders_grouped_payload_and_unavailable_sandbox() {
        let doc = json!({
            "active_connection": "vertex-conn",
            "omp_presets": [
                { "name": "deep-think", "thinking": "high", "ready": true }
            ],
            "freehand_connections": [
                { "id": "vertex-conn", "provider": "vertex", "model": "gemini-pro", "ready": true }
            ],
            "builtin_presets": [
                { "id": "local-model", "source": "local", "harnesses": ["eva"], "ready": false, "detail": "No local server answering" }
            ],
            "sandbox": {
                "available": false,
                "backend": "unavailable",
                "reason": "OS sandbox is not available on native Windows; use WSL2 or Linux"
            }
        });

        let lines = render_preset_list(&doc, &Style::plain());
        let joined = lines.join("\n");
        assert!(joined.contains("deep-think"), "{joined}");
        assert!(joined.contains("vertex-conn [active]"), "{joined}");
        assert!(joined.contains("local-model"), "{joined}");
        assert!(joined.contains("OS sandbox: unavailable (backend: unavailable)"), "{joined}");
    }

    #[test]
    fn run_preset_with_handles_json_and_errors() {
        let api_ok = StubPresetApi {
            response: Ok(json!({ "presets": [], "sandbox": { "available": false, "backend": "unavailable" } })),
        };
        let code = run_preset_with(&api_ok, PresetAction::List, true, &Style::plain()).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);

        let api_404 = StubPresetApi {
            response: Err(DaemonError::NotFound { message: None }),
        };
        let code = run_preset_with(&api_404, PresetAction::List, false, &Style::plain()).unwrap();
        assert_eq!(code, ExitCode::from(1));
    }

    #[test]
    fn renders_canonical_eva_local_presets_report_without_duplicating_connections() {
        let report = json!({
            "checked_at": "2026-12-08T00:00:00Z",
            "sandbox": {
                "available": true,
                "backend": "bubblewrap",
                "reason": "Linux Bubblewrap (bwrap) is available."
            },
            "omp": {
                "installed": true,
                "version": "19.4.9",
                "supports_preset": true,
                "supports_advisor": true,
                "supports_rpc_ui": true,
                "presets": [
                    { "name": "vertex-fast", "default_model": "google/gemini-flash", "thinking_level": "medium" }
                ]
            },
            "freehand": {
                "installed": true,
                "active_connection": "chatgpt",
                "auth_file_present": true,
                "google_adc_present": false,
                "connections": [
                    { "id": "chatgpt", "name": "ChatGPT", "provider": "openai-responses", "model": "gpt-6.1-sol", "auth_kind": "chatgpt", "active": true, "ready": true, "detail": "Ready (ChatGPT sign-in present)." }
                ]
            },
            "presets": [
                {
                    "id": "omp:vertex-fast",
                    "name": "vertex-fast",
                    "label": "vertex-fast",
                    "harness": "omp",
                    "source": "omp_config",
                    "provider": "google",
                    "model": "google/gemini-flash",
                    "thinking_level": "medium",
                    "ready": true,
                    "active": false,
                    "detail": "Ready (omp 19.4.9)"
                },
                {
                    "id": "freehand:chatgpt",
                    "name": "chatgpt",
                    "label": "ChatGPT",
                    "harness": "freehand",
                    "source": "freehand_config",
                    "provider": "openai-responses",
                    "model": "gpt-6.1-sol",
                    "auth_kind": "chatgpt",
                    "ready": true,
                    "active": true,
                    "detail": "Ready (ChatGPT sign-in present)."
                }
            ]
        });
        let lines = render_preset_list(&report, &Style::plain());
        let joined = lines.join("\n");
        assert_eq!(
            joined.matches("chatgpt [active]").count(),
            1,
            "must not duplicate freehand connection:\n{joined}"
        );
        assert_eq!(
            joined.matches("vertex-fast").count(),
            1,
            "must not duplicate omp preset:\n{joined}"
        );
        assert!(joined.contains("OMP (19.4.9) capabilities: rpc-ui, preset, advisor"), "{joined}");
        assert!(joined.contains("OS sandbox: available (backend: bubblewrap)"), "{joined}");
    }
}
