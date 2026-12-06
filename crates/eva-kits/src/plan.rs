use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use ring::digest::{digest, SHA256};
use serde_json::{Map, Value};

use crate::detect::{read_package_json, rule_holds, scan_folder, ScanResult};
use crate::env::HostEnv;
use crate::paths::{
    canonical, inside, peek_regular, plain, read_existing_text, unix_newlines, ExistingFile,
    BAD_NAME,
};
use crate::types::{
    Kit, KitError, McpEntry, Plan, PlanAction, PlanItem, PlanItemKind, PlanOptions, PlanServerRow,
    PlanSkillRow, BAD_AGENT, BAD_PLAN, CLAUDE_AGENTS_MD, DIFF_WORK, HARNESSES,
    LEGACY_PROJECT_FILE, MAX_DIFF, MAX_FILE, MAX_FILES, MAX_LEVELS, MAX_PROJECT,
    MAX_PROJECT_SERVERS, MAX_TEXT, NO_COMMAND, PROJECT_FILE, SCAN_CAP, TOOLS,
};
use crate::validate::{
    catalog_bundled, clean_server, clean_server_from_entry, entry_available, entry_installed,
    entry_visible, mcp_row, offered_skills, portable_issues, skill_row, CleanServer, LAUNCH_KEYS,
};

const LOCKS: &[(&str, &[&str])] = &[
    ("pnpm", &["pnpm-lock.yaml"]),
    ("yarn", &["yarn.lock"]),
    ("bun", &["bun.lock", "bun.lockb"]),
];

const CLAUDE_NAMES: &[&str] = &["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"];

fn unreadable_project(source: &str) -> String {
    format!(
        "{source} is not a file Eva can read. Fix or delete it, then reopen Project setup."
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    let d = digest(&SHA256, bytes);
    let mut out = String::with_capacity(64);
    for b in d.as_ref() {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn detect_manager(root: &Path) -> &'static str {
    for &(name, locks) in LOCKS {
        if locks.iter().any(|lock| root.join(lock).exists()) {
            return name;
        }
    }
    "npm"
}

/// Fill `{{project}}` and `{{cmd:...}}` placeholders in a template using `workspace`.
pub fn fill(template: &str, workspace: &Path) -> Result<String, KitError> {
    let root = canonical(workspace)?;
    fill_canonical(template, &root)
}

fn fill_canonical(template: &str, root: &Path) -> Result<String, KitError> {
    let package = read_package_json(root);
    let scripts = package
        .as_ref()
        .and_then(|p| p.get("scripts"))
        .and_then(Value::as_object);
    let manager = detect_manager(root);
    let folder_name = root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let project_name = {
        let cleaned = plain(&folder_name, 80);
        if cleaned.is_empty() {
            "Project".to_string()
        } else {
            cleaned
        }
    };

    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(pos) = rest.find("{{") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let replacement = if after.starts_with("{{project}}") {
            Some(("{{project}}".len(), project_name.clone()))
        } else if let Some(cmd) = [
            ("{{cmd:install}}", "install"),
            ("{{cmd:dev}}", "dev"),
            ("{{cmd:test}}", "test"),
            ("{{cmd:lint}}", "lint"),
            ("{{cmd:build}}", "build"),
            ("{{cmd:typecheck}}", "typecheck"),
        ]
        .iter()
        .find(|(pat, _)| after.starts_with(*pat))
        {
            let value = if package.is_none() {
                NO_COMMAND.to_string()
            } else if cmd.1 == "install" {
                format!("{manager} install")
            } else if scripts
                .and_then(|s| s.get(cmd.1))
                .is_some_and(Value::is_string)
            {
                format!("{manager} run {}", cmd.1)
            } else {
                NO_COMMAND.to_string()
            };
            Some((cmd.0.len(), value))
        } else {
            None
        };

        if let Some((len, val)) = replacement {
            out.push_str(&val);
            rest = &after[len..];
        } else {
            out.push_str("{{");
            rest = &after[2..];
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn is_writable_path(path: &str) -> bool {
    if path == "AGENTS.md" {
        return true;
    }
    let parts: Vec<&str> = path.split('/').collect();
    (parts.len() == 4 || parts.len() == 5)
        && (parts[0] == ".agents" || parts[0] == ".claude")
        && parts[1] == "skills"
        && parts[2..].iter().all(|p| !p.is_empty())
}

struct LoadedProject {
    servers: BTreeMap<String, CleanServer>,
    errors: Vec<String>,
    extra: Map<String, Value>,
    broken: bool,
    from_legacy: bool,
    source_path: &'static str,
}

fn missing_path(path: &Path) -> bool {
    matches!(
        fs::metadata(path),
        Err(err)
            if err.kind() == std::io::ErrorKind::NotFound
                || err.kind() == std::io::ErrorKind::NotADirectory
    )
}

fn load_project(root: &Path, platform: &str) -> LoadedProject {
    let mut found = LoadedProject {
        servers: BTreeMap::new(),
        errors: Vec::new(),
        extra: Map::new(),
        broken: false,
        from_legacy: false,
        source_path: PROJECT_FILE,
    };
    let primary = root.join(".eva").join("project.json");
    let legacy = root.join(".agent-workbench").join("project.json");
    let path = if !missing_path(&primary) {
        primary
    } else if !missing_path(&legacy) {
        found.from_legacy = true;
        found.source_path = LEGACY_PROJECT_FILE;
        legacy
    } else {
        return found;
    };

    let raw = peek_regular(&path, MAX_PROJECT);
    let data: Option<Value> = raw.and_then(|bytes| {
        if bytes.len() > MAX_PROJECT {
            return None;
        }
        let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        let text = std::str::from_utf8(b).ok()?;
        serde_json::from_str(text).ok()
    });

    let Some(obj) = data.as_ref().and_then(Value::as_object) else {
        found.errors.push(unreadable_project(found.source_path));
        found.broken = true;
        return found;
    };
    let version_ok = obj.get("version").and_then(Value::as_u64) == Some(1);
    let mcp_ok = match obj.get("mcp") {
        None => true,
        Some(Value::Object(_)) => true,
        _ => false,
    };
    if !version_ok || !mcp_ok {
        found.errors.push(unreadable_project(found.source_path));
        found.broken = true;
        return found;
    }

    if let Some(listed) = obj.get("mcp").and_then(Value::as_object) {
        let mut names: Vec<&String> = listed.keys().collect();
        names.sort();
        if names.len() > MAX_PROJECT_SERVERS {
            names.truncate(MAX_PROJECT_SERVERS);
            found.errors.push(format!(
                "{} lists more than {MAX_PROJECT_SERVERS} servers. \
                 Eva uses the first {MAX_PROJECT_SERVERS} by name.",
                found.source_path
            ));
        }
        for name in names {
            match clean_server(name, &listed[name], platform) {
                Ok(server) => {
                    found.servers.insert(name.clone(), server);
                }
                Err(err) => found.errors.push(err),
            }
        }
    }

    for (k, v) in obj {
        if k != "version" && k != "mcp" {
            found.extra.insert(k.clone(), v.clone());
        }
    }
    found
}

fn normalize_project_skills(extra: &mut Map<String, Value>, offered: &[String]) {
    let Some(Value::Array(items)) = extra.get_mut("skills") else {
        return;
    };
    let bundled = catalog_bundled();
    let mut seen = BTreeSet::new();
    let mut normalized = Vec::with_capacity(items.len());
    for item in items.drain(..) {
        if let Value::String(name) = item {
            let mapped = if let Some(stripped) = name.strip_prefix("workbench-") {
                let known = offered.iter().any(|o| o == stripped)
                    || bundled.iter().any(|k| k.skill_files.contains_key(stripped));
                if known {
                    stripped.to_string()
                } else {
                    name
                }
            } else {
                name
            };
            if seen.insert(mapped.clone()) {
                normalized.push(Value::String(mapped));
            }
        } else {
            normalized.push(item);
        }
    }
    *items = normalized;
}

/// Serialize normalized servers + extra fields into `.eva/project.json` text.
pub fn project_text(servers: &BTreeMap<String, CleanServer>, extra: &Map<String, Value>) -> String {
    let mut mcp = Map::new();
    for (name, server) in servers {
        let mut entry = Map::new();
        let has_platforms = !server.platforms.is_empty();
        for &key in LAUNCH_KEYS {
            if has_platforms && (key == "command" || key == "args") {
                continue;
            }
            match key {
                "transport" if !server.transport.is_empty() => {
                    entry.insert(key.into(), Value::String(server.transport.clone()));
                }
                "command" if !server.command.is_empty() => {
                    entry.insert(key.into(), Value::String(server.command.clone()));
                }
                "args" if !server.args.is_empty() => {
                    entry.insert(
                        key.into(),
                        Value::Array(server.args.iter().cloned().map(Value::String).collect()),
                    );
                }
                "env" if !server.env.is_empty() => {
                    let mut em = Map::new();
                    for (ek, ev) in &server.env {
                        em.insert(ek.clone(), Value::String(ev.clone()));
                    }
                    entry.insert(key.into(), Value::Object(em));
                }
                "env_from" if !server.env_from.is_empty() => {
                    entry.insert(
                        key.into(),
                        Value::Array(server.env_from.iter().cloned().map(Value::String).collect()),
                    );
                }
                "url" if !server.url.is_empty() => {
                    entry.insert(key.into(), Value::String(server.url.clone()));
                }
                "header_env" if !server.header_env.is_empty() => {
                    let mut hm = Map::new();
                    for (hk, hv) in &server.header_env {
                        hm.insert(hk.clone(), Value::String(hv.clone()));
                    }
                    entry.insert(key.into(), Value::Object(hm));
                }
                "bearer_env" if !server.bearer_env.is_empty() => {
                    entry.insert(key.into(), Value::String(server.bearer_env.clone()));
                }
                "platforms" if has_platforms => {
                    let mut pm = Map::new();
                    for (sys, cmd) in &server.platforms {
                        let mut cm = Map::new();
                        cm.insert("command".into(), Value::String(cmd.command.clone()));
                        if !cmd.args.is_empty() {
                            cm.insert(
                                "args".into(),
                                Value::Array(
                                    cmd.args.iter().cloned().map(Value::String).collect(),
                                ),
                            );
                        }
                        pm.insert(sys.clone(), Value::Object(cm));
                    }
                    entry.insert(key.into(), Value::Object(pm));
                }
                _ => {}
            }
        }
        entry.insert("enabled".into(), Value::Bool(server.enabled));
        mcp.insert(name.clone(), Value::Object(entry));
    }

    let mut doc = Map::new();
    doc.insert("version".into(), Value::Number(1.into()));
    for (k, v) in extra {
        if k != "version" && k != "mcp" {
            doc.insert(k.clone(), v.clone());
        }
    }
    doc.insert("mcp".into(), Value::Object(mcp));

    let mut text = serde_json::to_string_pretty(&Value::Object(doc))
        .expect("serializing project.json");
    text.push('\n');
    text
}

fn parse_cli_version(cli_version: &str) -> Option<(u32, u32, u32)> {
    let mut nums = Vec::new();
    let mut cur = String::new();
    for ch in cli_version.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(n) = cur.parse::<u32>() {
                nums.push(n);
            }
            cur.clear();
            if nums.len() >= 3 {
                break;
            }
        }
    }
    if !cur.is_empty() && nums.len() < 3 {
        if let Ok(n) = cur.parse::<u32>() {
            nums.push(n);
        }
    }
    if nums.len() >= 3 {
        Some((nums[0], nums[1], nums[2]))
    } else {
        None
    }
}

fn ancestors_bounded(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut cur = Some(root);
    while let Some(p) = cur {
        out.push(p.to_path_buf());
        if out.len() >= MAX_LEVELS + 1 {
            break;
        }
        cur = p.parent();
    }
    out
}

fn pointer_needed(
    root: &Path,
    harness: &str,
    cli_version: &str,
    assume_agents: bool,
) -> bool {
    if harness != "Claude Code" {
        return false;
    }
    if !(assume_agents || root.join("AGENTS.md").is_file()) {
        return false;
    }
    if fs::symlink_metadata(root.join("CLAUDE.md")).is_ok()
        || fs::symlink_metadata(root.join(".claude").join("CLAUDE.md")).is_ok()
    {
        return false;
    }

    let mut all_up = ancestors_bounded(root);
    all_up.reverse();
    let mut claude_files: Vec<(PathBuf, &str, PathBuf)> = Vec::new();
    for folder in &all_up {
        for &name in CLAUDE_NAMES {
            let candidate = folder.join(name);
            if candidate.is_file() {
                claude_files.push((folder.clone(), name, candidate));
            }
        }
    }

    // Check if any CLAUDE.md in `root` already imports AGENTS.md (already checked root has none above).
    if !claude_files.is_empty() {
        return true;
    }
    let version = parse_cli_version(cli_version);
    !matches!(version, Some(v) if v >= CLAUDE_AGENTS_MD)
}

fn span(start: usize, count: usize) -> String {
    let s = if count > 0 { start + 1 } else { start };
    if count == 1 {
        format!("{s}")
    } else {
        format!("{s},{count}")
    }
}

fn coarse_diff(a: &[&str], b: &[&str], path: &str) -> Vec<String> {
    let limit = a.len().min(b.len());
    let mut head = 0;
    while head < limit && a[head] == b[head] {
        head += 1;
    }
    let mut tail = 0;
    while tail < limit - head && a[a.len() - 1 - tail] == b[b.len() - 1 - tail] {
        tail += 1;
    }
    let gone = &a[head..a.len() - tail];
    let come = &b[head..b.len() - tail];
    if gone.is_empty() && come.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    lines.push(format!("--- {path}"));
    lines.push(format!("+++ {path}"));
    lines.push(format!(
        "@@ -{} +{} @@",
        span(head, gone.len()),
        span(head, come.len())
    ));
    for line in gone {
        lines.push(format!("-{line}"));
    }
    for line in come {
        lines.push(format!("+{line}"));
    }
    lines
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffOp {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

fn lcs_ops(a: &[&str], b: &[&str]) -> Vec<DiffOp> {
    let m = a.len();
    let n = b.len();
    let mut dp = vec![vec![0u32; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            if a[i] == b[j] {
                dp[i][j] = dp[i + 1][j + 1] + 1;
            } else {
                dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
            }
        }
    }
    let mut ops = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < m && j < n {
        if a[i] == b[j] {
            ops.push(DiffOp::Equal(i, j));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            ops.push(DiffOp::Delete(i));
            i += 1;
        } else {
            ops.push(DiffOp::Insert(j));
            j += 1;
        }
    }
    while i < m {
        ops.push(DiffOp::Delete(i));
        i += 1;
    }
    while j < n {
        ops.push(DiffOp::Insert(j));
        j += 1;
    }
    ops
}

fn unified_diff(old: &str, new: &str, path: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let lines = if a.len().saturating_mul(b.len()) > DIFF_WORK {
        coarse_diff(&a, &b, path)
    } else {
        let ops = lcs_ops(&a, &b);
        let changed: Vec<usize> = ops
            .iter()
            .enumerate()
            .filter(|(_, op)| !matches!(op, DiffOp::Equal(_, _)))
            .map(|(idx, _)| idx)
            .collect();
        if changed.is_empty() {
            Vec::new()
        } else {
            let ctx = 3usize;
            let mut ranges: Vec<(usize, usize)> = Vec::new();
            for idx in changed {
                let lo = idx.saturating_sub(ctx);
                let hi = (idx + ctx + 1).min(ops.len());
                if let Some(last) = ranges.last_mut() {
                    if lo <= last.1 {
                        last.1 = hi;
                        continue;
                    }
                }
                ranges.push((lo, hi));
            }
            let mut out = vec![format!("--- {path}"), format!("+++ {path}")];
            for (lo, hi) in ranges {
                let mut a_start = None;
                let mut b_start = None;
                let mut a_count = 0usize;
                let mut b_count = 0usize;
                let mut body = Vec::new();
                for &op in &ops[lo..hi] {
                    match op {
                        DiffOp::Equal(ai, bi) => {
                            if a_start.is_none() {
                                a_start = Some(ai);
                            }
                            if b_start.is_none() {
                                b_start = Some(bi);
                            }
                            a_count += 1;
                            b_count += 1;
                            body.push(format!(" {}", a[ai]));
                        }
                        DiffOp::Delete(ai) => {
                            if a_start.is_none() {
                                a_start = Some(ai);
                            }
                            a_count += 1;
                            body.push(format!("-{}", a[ai]));
                        }
                        DiffOp::Insert(bi) => {
                            if b_start.is_none() {
                                b_start = Some(bi);
                            }
                            b_count += 1;
                            body.push(format!("+{}", b[bi]));
                        }
                    }
                }
                out.push(format!(
                    "@@ -{} +{} @@",
                    span(a_start.unwrap_or(0), a_count),
                    span(b_start.unwrap_or(0), b_count)
                ));
                out.extend(body);
            }
            out
        }
    };

    let mut kept = Vec::new();
    let mut size = 0usize;
    for line in lines {
        size += line.len() + 1;
        kept.push(line);
        if size > MAX_DIFF + 1 {
            break;
        }
    }
    let text = kept.join("\n");
    if text.len() <= MAX_DIFF {
        text
    } else {
        let mut end = MAX_DIFF;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}\n… diff shortened", &text[..end])
    }
}

fn file_item(
    root: &Path,
    path: &str,
    kind: PlanItemKind,
    text: String,
    allow_update: bool,
    update_reason: &str,
) -> PlanItem {
    let sha_after = sha256_hex(text.as_bytes());
    let target = match inside(root, path) {
        Ok(p) => p,
        Err(err) => {
            return PlanItem {
                path: path.to_string(),
                kind,
                action: PlanAction::Skip,
                reason: err.0,
                diff: String::new(),
                content: String::new(),
                sha_before: String::new(),
                sha_after,
            };
        }
    };

    match read_existing_text(&target, MAX_TEXT) {
        ExistingFile::Opaque => PlanItem {
            path: path.to_string(),
            kind,
            action: PlanAction::Skip,
            reason: format!("{path} is not a text file Eva can compare. Your file is kept."),
            diff: String::new(),
            content: String::new(),
            sha_before: String::new(),
            sha_after,
        },
        ExistingFile::Missing => PlanItem {
            path: path.to_string(),
            kind,
            action: PlanAction::Create,
            reason: String::new(),
            diff: String::new(),
            content: text,
            sha_before: String::new(),
            sha_after,
        },
        ExistingFile::Text(old) => {
            let sha_before = sha256_hex(old.as_bytes());
            if old == text {
                PlanItem {
                    path: path.to_string(),
                    kind,
                    action: PlanAction::Skip,
                    reason: "Already up to date.".to_string(),
                    diff: String::new(),
                    content: String::new(),
                    sha_before,
                    sha_after,
                }
            } else {
                let diff = unified_diff(&old, &text, path);
                if allow_update {
                    PlanItem {
                        path: path.to_string(),
                        kind,
                        action: PlanAction::Update,
                        reason: update_reason.to_string(),
                        diff,
                        content: text,
                        sha_before,
                        sha_after,
                    }
                } else {
                    PlanItem {
                        path: path.to_string(),
                        kind,
                        action: PlanAction::Skip,
                        reason: format!("{path} already exists. Your file is kept."),
                        diff,
                        content: String::new(),
                        sha_before,
                        sha_after,
                    }
                }
            }
        }
    }
}

fn choose_skills(
    asked: Option<&[String]>,
    offered: &[String],
    preset: &[String],
) -> Result<BTreeSet<String>, KitError> {
    let Some(asked) = asked else {
        return Ok(preset.iter().cloned().collect());
    };
    let mut chosen = BTreeSet::new();
    for item in asked {
        if offered.iter().any(|o| o == item) {
            chosen.insert(item.clone());
        } else if let Some(stripped) = item.strip_prefix("workbench-") {
            if offered.iter().any(|o| o == stripped) {
                chosen.insert(stripped.to_string());
                continue;
            }
            return Err(KitError::new(format!(
                "That kit does not include {}.",
                plain(item, 80)
            )));
        } else {
            return Err(KitError::new(format!(
                "That kit does not include {}.",
                plain(item, 80)
            )));
        }
    }
    Ok(chosen)
}

fn choose_items(
    asked: Option<&[String]>,
    offered: &[String],
    preset: &[String],
) -> Result<BTreeSet<String>, KitError> {
    let Some(asked) = asked else {
        return Ok(preset.iter().cloned().collect());
    };
    for item in asked {
        if !offered.iter().any(|o| o == item) {
            return Err(KitError::new(format!(
                "That kit does not include {}.",
                plain(item, 80)
            )));
        }
    }
    Ok(asked.iter().cloned().collect())
}

fn entry_preset(entry: &McpEntry, scan: &ScanResult, env: &dyn HostEnv) -> bool {
    entry.is_default()
        && rule_holds(entry.when(), scan)
        && entry_available(entry, env)
        && entry_installed(entry, env)
}

fn missing_tools(entry: &McpEntry, env: &dyn HostEnv) -> Vec<String> {
    entry
        .requires()
        .iter()
        .filter(|tool| {
            let bin = TOOLS
                .iter()
                .find(|(k, _)| *k == tool.as_str())
                .map(|(_, v)| *v)
                .unwrap_or("");
            !bin.is_empty() && !env.which(bin)
        })
        .cloned()
        .collect()
}

fn kept_warnings(
    root: &Path,
    mcp_set: &BTreeMap<String, CleanServer>,
    platform: &str,
) -> Vec<String> {
    let loaded = load_project(root, platform);
    let present = loaded.servers;
    let source = loaded.source_path;
    let mut notes = Vec::new();
    for (name, ours) in mcp_set {
        if let Some(mine) = present.get(name) {
            if !mine.launch_eq(ours) {
                notes.push(format!(
                    "This folder already defines {name} as {}, which is not the kit's version. \
                     Your definition is kept and is the one that runs. \
                     Remove {name} from {source} first if you want the kit's.",
                    mine.summary()
                ));
            }
        }
    }
    notes
}

fn compute_plan_id(items: &[PlanItem]) -> String {
    let rows: Vec<[&str; 4]> = items
        .iter()
        .map(|i| {
            let act = match i.action {
                PlanAction::Create => "create",
                PlanAction::Update => "update",
                PlanAction::Skip => "skip",
            };
            [
                i.path.as_str(),
                act,
                i.sha_before.as_str(),
                i.sha_after.as_str(),
            ]
        })
        .collect();
    let encoded = serde_json::to_string(&rows).expect("serialize plan id rows");
    sha256_hex(encoded.as_bytes())
}

/// Plan what a loaded `Kit` would write into `workspace` for `harness`.
pub fn plan_kit(
    kit: &Kit,
    workspace: &Path,
    harness: &str,
    options: &PlanOptions,
    env: &dyn HostEnv,
) -> Result<Plan, KitError> {
    if !HARNESSES.contains(&harness) {
        return Err(KitError::new(BAD_AGENT));
    }
    let root = canonical(workspace)?;
    let scan = scan_folder(&root, SCAN_CAP);

    let offered = offered_skills(kit);
    let offered_names: Vec<String> = offered.iter().map(|s| s.name.clone()).collect();
    let preset_skills: Vec<String> = offered
        .iter()
        .filter(|s| rule_holds(s.when.as_ref(), &scan))
        .map(|s| s.name.clone())
        .collect();
    let chosen_skills = choose_skills(
        options.skills.as_deref(),
        &offered_names,
        &preset_skills,
    )?;

    let shown: Vec<&McpEntry> = kit
        .mcp
        .iter()
        .filter(|e| entry_visible(e, env))
        .collect();
    let shown_ids: Vec<String> = shown.iter().map(|e| e.ident()).collect();
    let preset_servers: Vec<String> = shown
        .iter()
        .filter(|e| entry_preset(e, &scan, env))
        .map(|e| e.ident())
        .collect();
    let mut chosen_ids = choose_items(
        options.servers.as_deref(),
        &shown_ids,
        &preset_servers,
    )?;
    if !env.is_windows() {
        chosen_ids.remove("builtin:desktop");
    }

    let mut files: BTreeMap<String, String> = BTreeMap::new();
    let agents_md = if !kit.agents_md.is_empty() {
        let filled = fill_canonical(&kit.agents_md, &root)?;
        files.insert("AGENTS.md".to_string(), filled.clone());
        filled
    } else {
        String::new()
    };

    for name in &chosen_skills {
        if let Some(skill_map) = kit.skill_files.get(name) {
            for (rel, text) in skill_map {
                files.insert(format!(".agents/skills/{name}/{rel}"), text.clone());
            }
        }
    }

    // Validate wanted files (matches project_setup._wanted_files)
    if files.len() > MAX_FILES {
        return Err(KitError::new(BAD_PLAN));
    }
    let mut clean_files: BTreeMap<String, String> = BTreeMap::new();
    for (path, text) in files {
        if !is_writable_path(&path) || text.len() > MAX_FILE || text.contains('\0') {
            return Err(KitError::new(BAD_PLAN));
        }
        if let Err(err) = inside(&root, &path) {
            if err.0 == BAD_NAME {
                return Err(KitError::new(BAD_PLAN));
            }
        }
        clean_files.insert(path, unix_newlines(&text));
    }

    if harness == "Claude Code" {
        let mirrored: Vec<(String, String)> = clean_files
            .iter()
            .filter_map(|(path, text)| {
                path.strip_prefix(".agents")
                    .filter(|rest| rest.starts_with("/skills/"))
                    .map(|rest| (format!(".claude{rest}"), text.clone()))
            })
            .collect();
        for (p, t) in mirrored {
            clean_files.insert(p, t);
        }
    }

    let mut mcp_set: BTreeMap<String, CleanServer> = BTreeMap::new();
    for entry in &shown {
        if let McpEntry::Server(s) = entry {
            if chosen_ids.contains(&s.name) {
                let mut cleaned = clean_server_from_entry(s, env.platform());
                cleaned.enabled = true;
                mcp_set.insert(s.name.clone(), cleaned);
            }
        }
    }

    let mut items = Vec::new();
    let mut warnings = Vec::new();

    let writes_agents = clean_files.contains_key("AGENTS.md");
    if let Some(text) = clean_files.remove("AGENTS.md") {
        warnings.extend(portable_issues(&text));
        items.push(file_item(
            &root,
            "AGENTS.md",
            PlanItemKind::Instructions,
            text,
            false,
            "",
        ));
    }

    if pointer_needed(&root, harness, &options.cli_version, writes_agents) {
        items.push(file_item(
            &root,
            "CLAUDE.md",
            PlanItemKind::Pointer,
            "@AGENTS.md\n".to_string(),
            false,
            "",
        ));
    }

    for (path, text) in clean_files {
        items.push(file_item(&root, &path, PlanItemKind::Skill, text, false, ""));
    }

    if !mcp_set.is_empty() {
        let mut found = load_project(&root, env.platform());
        normalize_project_skills(&mut found.extra, &offered_names);
        warnings.extend(found.errors);
        if found.broken {
            items.push(PlanItem {
                path: PROJECT_FILE.to_string(),
                kind: PlanItemKind::Mcp,
                action: PlanAction::Skip,
                reason: unreadable_project(found.source_path),
                diff: String::new(),
                content: String::new(),
                sha_before: String::new(),
                sha_after: String::new(),
            });
        } else {
            let mut kept = Vec::new();
            for (name, server) in &mcp_set {
                if found.servers.contains_key(name) {
                    kept.push(name.clone());
                } else {
                    found.servers.insert(name.clone(), server.clone());
                }
            }
            if found.servers.len() > MAX_PROJECT_SERVERS {
                return Err(KitError::new(format!(
                    "{PROJECT_FILE} can list at most {MAX_PROJECT_SERVERS} servers. \
                     Remove one, then try again."
                )));
            }
            kept.sort();
            let note = if kept.is_empty() {
                String::new()
            } else {
                format!("Kept your existing definition of {}.", kept.join(", "))
            };
            let text = project_text(&found.servers, &found.extra);
            let mut item = file_item(
                &root,
                PROJECT_FILE,
                PlanItemKind::Mcp,
                text,
                true,
                &note,
            );
            if found.from_legacy {
                let legacy_note = format!(
                    "Settings were read from {LEGACY_PROJECT_FILE} and will be written to {PROJECT_FILE}. \
                     You can remove {LEGACY_PROJECT_FILE} after applying this plan."
                );
                warnings.push(legacy_note.clone());
                if item.reason.is_empty() {
                    item.reason = legacy_note;
                } else {
                    item.reason = format!("{} {legacy_note}", item.reason);
                }
            }
            items.push(item);
        }
    }

    warnings.extend(kept_warnings(&root, &mcp_set, env.platform()));

    let mut builtins = BTreeMap::new();
    for entry in &kit.mcp {
        if let McpEntry::Builtin(b) = entry {
            if chosen_ids.contains(&entry.ident()) {
                builtins.insert(b.builtin.clone(), true);
            }
        }
    }

    let skill_rows: Vec<PlanSkillRow> = offered
        .iter()
        .map(|s| {
            let sr = skill_row(kit, s);
            PlanSkillRow {
                selected: chosen_skills.contains(&sr.name),
                name: sr.name,
                description: sr.description,
            }
        })
        .collect();

    let server_rows: Vec<PlanServerRow> = shown
        .iter()
        .map(|e| PlanServerRow {
            row: mcp_row(e, env),
            selected: chosen_ids.contains(&e.ident()),
            missing: missing_tools(e, env),
        })
        .collect();

    Ok(Plan {
        id: compute_plan_id(&items),
        workspace: root.to_string_lossy().into_owned(),
        harness: harness.to_string(),
        kit: kit.id.clone(),
        items,
        warnings,
        agents_md,
        skills: skill_rows,
        servers: server_rows,
        builtins,
    })
}
