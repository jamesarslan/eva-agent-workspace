//! Built-in Guarded Makers (`Skill Maker` and `MCP Maker`).
//!
//! Makers scaffold local skills and minimal stdio MCP servers into a staging folder,
//! validate them strictly before offering them to the user, and always start disabled
//! (`enabled: false`) so nothing is switched on without explicit user approval.

use std::fs;
use std::path::{Path, PathBuf};

use eva_plugins::{validate_skill_dir, SkillValidationReport};
use serde::{Deserialize, Serialize};

use crate::recipe::FactoryLevel;

const MAX_SLUG_LEN: usize = 64;

/// Built-in Stage 7 Makers shipped with Eva.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltInMaker {
    SkillMaker,
    McpMaker,
}

impl BuiltInMaker {
    /// Stable short identifier used in API routes and responses.
    pub fn id(self) -> &'static str {
        match self {
            Self::SkillMaker => "skill",
            Self::McpMaker => "mcp",
        }
    }

    /// Plain display name shown to users.
    pub fn name(self) -> &'static str {
        match self {
            Self::SkillMaker => "Skill Maker",
            Self::McpMaker => "MCP Maker",
        }
    }

    /// Autonomy level enforced for built-in makers (always Guarded).
    pub fn level(self) -> FactoryLevel {
        FactoryLevel::Guarded
    }

    /// Full metadata blueprint for this built-in maker.
    pub fn blueprint(self) -> MakerBlueprint {
        match self {
            Self::SkillMaker => MakerBlueprint {
                id: self.id().to_string(),
                kind: self,
                name: self.name().to_string(),
                level: self.level(),
                description: "Builds a staged skill folder with SKILL.md, validates frontmatter and scans for leaked secrets, and leaves it disabled until approved.".to_string(),
                validation_rules: vec![
                    "Name must be a lowercase slug (ASCII letters, digits, hyphens; no '..' or path separators).".to_string(),
                    "SKILL.md must have valid YAML frontmatter with name and a description of at least 10 characters.".to_string(),
                    "Instructions must be non-empty and must not contain leaked secrets or tokens.".to_string(),
                    "Failed validations delete the staged folder immediately; valid skills start disabled (enabled: false).".to_string(),
                ],
                auto_enable: false,
            },
            Self::McpMaker => MakerBlueprint {
                id: self.id().to_string(),
                kind: self,
                name: self.name().to_string(),
                level: self.level(),
                description: "Scaffolds a minimal local stdio MCP server with zero network calls and registers it disabled until explicitly approved.".to_string(),
                validation_rules: vec![
                    "Server id must be a lowercase slug (ASCII letters, digits, hyphens; no '..' or path separators).".to_string(),
                    "Tool name must be a lowercase identifier (ASCII letters, digits, hyphens, underscores).".to_string(),
                    "Generated script is never executed during scaffolding; sandbox validation requires explicit command_approved: true.".to_string(),
                    "Registered servers always start disabled (enabled: false).".to_string(),
                ],
                auto_enable: false,
            },
        }
    }
}

/// Metadata describing one built-in maker, its autonomy level, and validation rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MakerBlueprint {
    pub id: String,
    pub kind: BuiltInMaker,
    pub name: String,
    pub level: FactoryLevel,
    pub description: String,
    pub validation_rules: Vec<String>,
    pub auto_enable: bool,
}

/// Return metadata blueprints for both built-in makers (`Skill Maker` and `MCP Maker`).
pub fn built_in_makers() -> Vec<MakerBlueprint> {
    vec![
        BuiltInMaker::SkillMaker.blueprint(),
        BuiltInMaker::McpMaker.blueprint(),
    ]
}

/// Result of scaffolding and validating a skill in a staging directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMakerResult {
    pub name: String,
    pub dir: PathBuf,
    /// Always `false`: staged skills are never switched on automatically.
    pub enabled: bool,
    pub validation: SkillValidationReport,
}

/// Result of scaffolding a minimal local stdio MCP server in a staging directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpMakerScaffold {
    pub id: String,
    pub name: String,
    pub tool_name: String,
    pub tool_description: String,
    pub dir: PathBuf,
    pub script_path: PathBuf,
    pub command: String,
    pub args: Vec<String>,
    /// Always `false`: scaffolded MCP servers are never switched on automatically.
    pub enabled: bool,
}

/// Scaffold a skill under `<target_parent>/<name>/SKILL.md` and validate it immediately.
///
/// If validation fails (including secret detection), the staged directory is deleted
/// before returning an error. Valid skills always return `enabled: false`.
pub fn scaffold_skill(
    target_parent: &Path,
    name: &str,
    description: &str,
    instructions: &str,
) -> Result<SkillMakerResult, String> {
    let slug = validate_slug(name, "skill name")?;
    let desc = description.trim();
    if desc.contains('\n') || desc.contains('\r') {
        return Err("Skill description must be a single line.".to_string());
    }
    let body = instructions.trim();

    let skill_dir = target_parent.join(&slug);
    fs::create_dir_all(&skill_dir).map_err(|err| {
        format!(
            "Failed to create skill directory '{}': {err}",
            skill_dir.display()
        )
    })?;

    let escaped_desc = json_escape_string(desc);
    let skill_md = format!(
        "---\nname: {slug}\ndescription: {escaped_desc}\n---\n\n{body}\n"
    );
    let skill_md_path = skill_dir.join("SKILL.md");
    if let Err(err) = fs::write(&skill_md_path, skill_md) {
        let _ = fs::remove_dir_all(&skill_dir);
        return Err(format!(
            "Failed to write '{}': {err}",
            skill_md_path.display()
        ));
    }

    let validation = validate_skill_dir(&skill_dir);
    if !validation.valid {
        let _ = fs::remove_dir_all(&skill_dir);
        let detail = if validation.errors.is_empty() {
            "unknown validation failure".to_string()
        } else {
            validation.errors.join("; ")
        };
        return Err(format!("Skill validation failed: {detail}"));
    }

    Ok(SkillMakerResult {
        name: slug,
        dir: skill_dir,
        enabled: false,
        validation,
    })
}

/// Scaffold a minimal, self-contained local stdio MCP server under `<staging_parent>/<id>/`.
///
/// The generated Python 3 script handles MCP JSON-RPC `initialize`, `notifications/initialized`,
/// `ping`, `tools/list`, and `tools/call` with zero network calls and zero secrets.
/// This function never executes the script and always returns `enabled: false`.
pub fn scaffold_mcp_server(
    staging_parent: &Path,
    id: &str,
    name: &str,
    tool_name: &str,
    tool_description: &str,
) -> Result<McpMakerScaffold, String> {
    let server_id = validate_slug(id, "MCP server id")?;
    let server_name = name.trim();
    if server_name.is_empty() {
        return Err("MCP server name must not be empty.".to_string());
    }
    let tool = validate_tool_name(tool_name)?;
    let tool_desc = tool_description.trim();
    if tool_desc.is_empty() {
        return Err("Tool description must not be empty.".to_string());
    }

    let server_dir = staging_parent.join(&server_id);
    fs::create_dir_all(&server_dir).map_err(|err| {
        format!(
            "Failed to create MCP staging directory '{}': {err}",
            server_dir.display()
        )
    })?;

    let script_path = server_dir.join("server.py");
    let script = render_stdio_mcp_script(&server_id, server_name, &tool, tool_desc);
    if let Err(err) = fs::write(&script_path, script) {
        let _ = fs::remove_dir_all(&server_dir);
        return Err(format!(
            "Failed to write MCP server script '{}': {err}",
            script_path.display()
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&script_path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = fs::set_permissions(&script_path, perms);
        }
    }

    let command = default_python_command().to_string();
    let args = vec![
        "-u".to_string(),
        script_path.to_string_lossy().into_owned(),
    ];

    Ok(McpMakerScaffold {
        id: server_id,
        name: server_name.to_string(),
        tool_name: tool,
        tool_description: tool_desc.to_string(),
        dir: server_dir,
        script_path,
        command,
        args,
        enabled: false,
    })
}

fn default_python_command() -> &'static str {
    #[cfg(windows)]
    {
        "python"
    }
    #[cfg(not(windows))]
    {
        "python3"
    }
}

fn validate_slug(raw: &str, field: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("Invalid {field}: must not be empty."));
    }
    if trimmed.len() > MAX_SLUG_LEN {
        return Err(format!(
            "Invalid {field} '{trimmed}': must be at most {MAX_SLUG_LEN} characters."
        ));
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return Err(format!(
            "Invalid {field} '{trimmed}': path separators and '..' are not allowed."
        ));
    }
    let bytes = trimmed.as_bytes();
    let starts_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let ends_ok = bytes[bytes.len() - 1].is_ascii_lowercase()
        || bytes[bytes.len() - 1].is_ascii_digit();
    let chars_ok = bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
    if !starts_ok || !ends_ok || !chars_ok {
        return Err(format!(
            "Invalid {field} '{trimmed}': use lowercase ASCII letters, digits, and hyphens."
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_tool_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Invalid tool_name: must not be empty.".to_string());
    }
    if trimmed.len() > MAX_SLUG_LEN {
        return Err(format!(
            "Invalid tool_name '{trimmed}': must be at most {MAX_SLUG_LEN} characters."
        ));
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return Err(format!(
            "Invalid tool_name '{trimmed}': path separators and '..' are not allowed."
        ));
    }
    let bytes = trimmed.as_bytes();
    let starts_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let chars_ok = bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_');
    if !starts_ok || !chars_ok {
        return Err(format!(
            "Invalid tool_name '{trimmed}': use lowercase ASCII letters, digits, hyphens, or underscores."
        ));
    }
    Ok(trimmed.to_string())
}

fn json_escape_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn render_stdio_mcp_script(
    server_id: &str,
    server_name: &str,
    tool_name: &str,
    tool_description: &str,
) -> String {
    let id_lit = json_escape_string(server_id);
    let name_lit = json_escape_string(server_name);
    let tool_lit = json_escape_string(tool_name);
    let desc_lit = json_escape_string(tool_description);

    format!(
        r#"#!/usr/bin/env python3
"""Minimal local stdio MCP server scaffolded by Eva MCP Maker.

Zero network calls, zero secrets. Speaks newline-delimited JSON-RPC 2.0 over stdin/stdout.
"""

import json
import sys

SERVER_ID = {id_lit}
SERVER_NAME = {name_lit}
TOOL_NAME = {tool_lit}
TOOL_DESCRIPTION = {desc_lit}
SUPPORTED_VERSIONS = ("2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05")


def write_message(payload):
    sys.stdout.write(json.dumps(payload, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def handle_request(req):
    req_id = req.get("id")
    method = req.get("method", "")
    params = req.get("params") or {{}}

    if method == "notifications/initialized" or req_id is None:
        return

    if method == "initialize":
        requested = params.get("protocolVersion")
        version = requested if requested in SUPPORTED_VERSIONS else SUPPORTED_VERSIONS[0]
        write_message({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": version,
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": SERVER_NAME, "version": "0.1.0"}},
            }},
        }})
        return

    if method == "ping":
        write_message({{"jsonrpc": "2.0", "id": req_id, "result": {{}}}})
        return

    if method == "tools/list":
        write_message({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "tools": [
                    {{
                        "name": TOOL_NAME,
                        "description": TOOL_DESCRIPTION,
                        "inputSchema": {{
                            "type": "object",
                            "properties": {{
                                "input": {{
                                    "type": "string",
                                    "description": "Input text for the tool",
                                }}
                            }},
                            "additionalProperties": False,
                        }},
                    }}
                ]
            }},
        }})
        return

    if method == "tools/call":
        called_name = params.get("name")
        arguments = params.get("arguments") or {{}}
        if called_name != TOOL_NAME:
            write_message({{
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {{
                    "code": -32602,
                    "message": f"Unknown tool: {{called_name}}",
                }},
            }})
            return
        text = str(arguments.get("input", ""))
        write_message({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "content": [{{"type": "text", "text": f"{{TOOL_NAME}}: {{text}}"}}],
                "isError": False,
            }},
        }})
        return

    write_message({{
        "jsonrpc": "2.0",
        "id": req_id,
        "error": {{"code": -32601, "message": f"Method not found: {{method}}"}},
    }})


def main():
    for raw_line in sys.stdin:
        line = raw_line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(req, dict):
            handle_request(req)


if __name__ == "__main__":
    main()
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    fn temp_root(label: &str) -> PathBuf {
        let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "eva-factory-makers-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn skill_maker_scaffolds_validates_and_rejects_secrets() {
        let root = temp_root("skill");

        // Built-in blueprint metadata is Guarded and never auto-enables.
        let makers = built_in_makers();
        assert_eq!(makers.len(), 2);
        assert!(makers.iter().all(|m| m.level == FactoryLevel::Guarded));
        assert!(makers.iter().all(|m| !m.auto_enable));

        // 1. Valid skill scaffolds, validates cleanly, and starts disabled.
        let ok = scaffold_skill(
            &root,
            "release-notes",
            "Summarizes merged pull requests into plain release notes.",
            "Read the commit titles and group them into Fixes and Changes.",
        )
        .expect("valid skill should succeed");
        assert_eq!(ok.name, "release-notes");
        assert!(!ok.enabled, "staged skill must start disabled");
        assert!(ok.validation.valid);
        assert_eq!(ok.dir, root.join("release-notes"));
        assert!(ok.dir.join("SKILL.md").is_file());

        // 2. Bad slugs (traversal / uppercase) are rejected before writing.
        for bad in ["../escape", "BadName", "a/b", ""] {
            let err = scaffold_skill(
                &root,
                bad,
                "A valid description of at least ten chars.",
                "Do the thing.",
            )
            .expect_err("bad slug must fail");
            assert!(
                err.to_ascii_lowercase().contains("invalid"),
                "unexpected error for '{bad}': {err}"
            );
        }

        // 3. Instructions containing a leaked secret fail validation and delete the staged folder.
        let fake_token = format!("{}{}", "ghp_", "a".repeat(36));
        let leaky_instructions = format!("Use this token to call the API: {fake_token}");
        let err = scaffold_skill(
            &root,
            "leaky-skill",
            "A valid description of at least ten chars.",
            &leaky_instructions,
        )
        .expect_err("skill containing a secret must be rejected");
        assert!(
            err.to_ascii_lowercase().contains("secret"),
            "error should mention secret detection: {err}"
        );
        assert!(
            !root.join("leaky-skill").exists(),
            "failed skill folder must be deleted on validation error"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mcp_maker_scaffolds_minimal_stdio_server() {
        let root = temp_root("mcp");

        let scaffold = scaffold_mcp_server(
            &root,
            "demo-echo",
            "Demo Echo MCP",
            "echo_text",
            "Echoes the provided input string back to the caller.",
        )
        .expect("valid MCP scaffold should succeed");

        assert_eq!(scaffold.id, "demo-echo");
        assert_eq!(scaffold.name, "Demo Echo MCP");
        assert_eq!(scaffold.tool_name, "echo_text");
        assert!(!scaffold.enabled, "scaffolded MCP server must start disabled");
        assert_eq!(scaffold.dir, root.join("demo-echo"));
        assert_eq!(scaffold.script_path, root.join("demo-echo").join("server.py"));
        assert!(scaffold.script_path.is_file());
        assert!(!scaffold.command.is_empty());
        assert_eq!(
            scaffold.args.last().map(String::as_str),
            Some(scaffold.script_path.to_string_lossy().as_ref())
        );

        let script = fs::read_to_string(&scaffold.script_path).expect("read server.py");
        assert!(script.contains("\"initialize\""));
        assert!(script.contains("\"tools/list\""));
        assert!(script.contains("\"tools/call\""));
        assert!(script.contains("echo_text"));
        assert!(!script.contains("urllib"));
        assert!(!script.contains("http.client"));

        // Invalid id or tool_name rejected without leaving staged dir behind.
        assert!(scaffold_mcp_server(&root, "../bad", "Bad", "echo", "Desc").is_err());
        assert!(scaffold_mcp_server(&root, "good-id", "Good", "Bad Tool!", "Desc").is_err());
        assert!(!root.join("good-id").exists());

        let _ = fs::remove_dir_all(&root);
    }
}
