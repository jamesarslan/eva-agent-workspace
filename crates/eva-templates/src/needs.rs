use crate::types::{FilledTemplate, NeedKind, NeedStatus, TemplateAction, TemplateNeeds};

/// Machine-state queries needed to check whether a template's prerequisites are met.
///
/// Production code implements this against `eva-packs`, `eva-plugins`, `eva-factory`,
/// settings, and the current folder; tests inject fakes.
pub trait EnvironmentCheck {
    fn is_pack_ready(&self, pack_id: &str) -> bool;
    fn is_plugin_on(&self, plugin_id: &str) -> bool;
    fn has_code_folder(&self) -> bool;
    fn factory_names(&self) -> Vec<String>;
    fn has_tool_model(&self) -> bool;
}

/// Evaluate every prerequisite declared in `needs` against `env`.
pub fn evaluate_needs(needs: &TemplateNeeds, env: &dyn EnvironmentCheck) -> Vec<NeedStatus> {
    let mut out = Vec::new();

    for pack_id in &needs.packs {
        let met = env.is_pack_ready(pack_id);
        let fix_command = format!("eva packs setup {pack_id}");
        out.push(NeedStatus {
            kind: NeedKind::Pack,
            target: Some(pack_id.clone()),
            met,
            label: format!("pack '{pack_id}'"),
            missing_message: format!(
                "this needs the pack '{pack_id}': set it up with `{fix_command}`"
            ),
            fix_command,
        });
    }

    for plugin_id in &needs.plugins {
        let met = env.is_plugin_on(plugin_id);
        let fix_command = format!("eva plugins add {plugin_id} <name>");
        out.push(NeedStatus {
            kind: NeedKind::Plugin,
            target: Some(plugin_id.clone()),
            met,
            label: format!("plugin '{plugin_id}'"),
            missing_message: format!(
                "this needs the plugin '{plugin_id}': set it up with `{fix_command}`"
            ),
            fix_command,
        });
    }

    if needs.code_folder {
        let met = env.has_code_folder();
        let fix_command = "cd <your-code-folder>".to_string();
        out.push(NeedStatus {
            kind: NeedKind::CodeFolder,
            target: None,
            met,
            label: "a code folder".to_string(),
            missing_message: format!("this needs a code folder: open it with `{fix_command}`"),
            fix_command,
        });
    }

    if needs.factory {
        let met = !env.factory_names().is_empty();
        let fix_command =
            "eva factory new --folder . --name <name> --check \"<test-cmd>\"".to_string();
        out.push(NeedStatus {
            kind: NeedKind::Factory,
            target: None,
            met,
            label: "a code factory".to_string(),
            missing_message: format!("this needs a code factory: set one up with `{fix_command}`"),
            fix_command,
        });
    }

    if needs.tool_model {
        let met = env.has_tool_model();
        let fix_command = "eva packs setup paid-chat".to_string();
        out.push(NeedStatus {
            kind: NeedKind::ToolModel,
            target: None,
            met,
            label: "a model that can use tools".to_string(),
            missing_message: format!(
                "this needs a model that can use tools: set it up with `{fix_command}`"
            ),
            fix_command,
        });
    }

    out
}

fn quote_arg(text: &str) -> String {
    let single_line = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let escaped = single_line.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Build the exact command line to run a filled template.
pub fn next_command(filled: &FilledTemplate, env: &dyn EnvironmentCheck) -> String {
    let quoted = quote_arg(&filled.words);
    match filled.action {
        TemplateAction::Chat => "eva chat".to_string(),
        TemplateAction::Run => format!("eva run {quoted}"),
        TemplateAction::Routine => format!("eva routines add {quoted}"),
        TemplateAction::Factory => {
            let names = env.factory_names();
            let factory_name = names.first().map(String::as_str).unwrap_or("NAME");
            format!("eva factory run {factory_name} {quoted}")
        }
    }
}
