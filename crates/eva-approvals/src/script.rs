//! Static safety inspection of conversation-written scripts, modeling code scripts as the inline
//! form of the same interpreter so one set of approval rules (`judge::analyze`, `code`, `own`)
//! handles both inline commands and written files.
use crate::judge::{analyze, normalize};
use crate::readable::quoted;
use crate::{code, is_secret_path, own, reason, Finding};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

const MAX_INNER: usize = 64;
const SQL_DROPS: &[&str] = &["drop table", "drop database", "drop schema", "truncate table", "flushall", "flushdb"];
const EXTRA_SECRETS: &[&str] = &[
    "/.npmrc", "/.pypirc", "/application_default_credentials.json", "/etc/shadow",
    "/etc/gshadow", "/etc/master.passwd", "/.kube/config", "/.docker/config.json",
    "/gcloud/access_tokens.db",
];

#[derive(Debug, Default)]
pub struct ScriptReport {
    pub findings: Vec<Finding>,
    pub inner_commands: Vec<String>,
}

pub fn is_remote_path(path: &Path, project: &Path) -> bool {
    own::is_elsewhere(path, Some(project)) || own::leads_elsewhere(path, Some(project)).is_some()
}

pub fn is_own_eva_path(path: &Path, project: &Path) -> bool {
    own::is_own_path(path, Some(project))
}

/// Checks whether a path is a secret/credential file, stripping `project` first when the path lies
/// inside it so ancestor folder names above the project never cause false positives.
pub fn is_private_path(path: &Path, project: &Path) -> bool {
    let norm = normalize(path);
    let abs = if norm.is_absolute() { norm.clone() } else { normalize(&project.join(&norm)) };
    if own::matches_secret(&abs, Some(project), false) {
        return true;
    }
    let rel = own::rest_below(&norm, &normalize(project))
        .or_else(|| project.canonicalize().ok().and_then(|p| own::rest_below(&norm, &p)));
    let s = rel.as_deref().unwrap_or(&norm).to_string_lossy();
    let t = s.trim();
    !t.is_empty() && !t.contains("://") && (is_secret_path(t) || is_extra_secret(t))
}

pub fn merge_finding(out: &mut Vec<Finding>, f: Finding) {
    if let Some(ex) = out.iter_mut().find(|e| e.reason == f.reason) {
        ex.irreversible |= f.irreversible;
    } else if f.reason == reason::RUNS_LATER {
        let pos = out.iter().position(|e| matches!(e.reason, reason::WRITE_OUTSIDE | reason::CHANGE_OUTSIDE | reason::PERMISSIONS_OUTSIDE));
        out.insert(pos.unwrap_or(out.len()), f);
    } else {
        out.push(f);
    }
}

fn irrev(reason: &'static str) -> Finding {
    Finding { reason, irreversible: true, session_allow_key: None }
}

fn is_extra_secret(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.contains("://") { return false; }
    let norm = format!("/{}", t.replace(['"', '\''], "").replace('\\', "/").to_ascii_lowercase().trim_matches('/'));
    EXTRA_SECRETS.iter().any(|s| norm.ends_with(s))
}

fn analyze_into(src: &str, bash: bool, skip_drop: bool, project: &Path, report: &mut ScriptReport) {
    for mut f in analyze(src, project, true, bash, bash).findings {
        if skip_drop && f.reason == reason::DATABASE_DROP { continue; }
        if f.reason == reason::EVA_SETTINGS { f = Finding::ask(reason::EVA_BY_CODE); }
        merge_finding(&mut report.findings, f);
    }
}

/// Inspect a script written during this conversation.
pub fn inspect_script(path: &Path, text: &str, command_line: &str, project: &Path) -> ScriptReport {
    const LANGS: &[(&str, &[&str], &[&str], &[&str])] = &[
        ("python", &["py"], &["python"], &["python", "python3", "pytest", "py.test"]),
        ("node", &["js", "mjs", "cjs", "ts", "mts", "cts", "tsx", "jsx"], &["node", "deno", "bun", "tsx"], &["node", "deno", "bun", "tsx", "ts-node", "jest", "vitest", "mocha"]),
        ("ruby", &["rb"], &["ruby"], &["ruby", "rspec"]),
        ("perl", &["pl"], &["perl"], &["perl"]),
        ("php", &["php"], &["php"], &["php", "phpunit"]),
        ("lua", &["lua"], &["lua"], &["lua"]),
    ];
    let mut r = ScriptReport::default();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let shebang = text.lines().next().and_then(|l| l.strip_prefix("#!")).unwrap_or("").to_ascii_lowercase();
    let cmd = command_line.to_ascii_lowercase();
    let has_cmd = |names: &[&str]| cmd.split(|c: char| c.is_whitespace() || ";|&()<>".contains(c))
        .any(|t| names.contains(&t.rsplit(['/', '\\']).next().unwrap_or(t)));
    let prog = (!matches!(ext.as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish")).then(|| {
        LANGS.iter().find(|(_, exts, ..)| exts.contains(&ext.as_str()))
            .or_else(|| LANGS.iter().find(|(_, _, sh, _)| sh.iter().any(|k| shebang.contains(k))))
            .or_else(|| shebang.is_empty().then(|| LANGS.iter().find(|(_, _, _, cs)| has_cmd(cs))).flatten())
            .map(|(p, ..)| *p)
    }).flatten();

    if matches!(name.as_str(), "makefile" | "gnumakefile" | "justfile" | ".justfile") || ext == "mk" {
        inspect_make(text, command_line, matches!(name.as_str(), "justfile" | ".justfile"), project, &mut r);
    } else if name == "package.json" {
        inspect_package_json(text, command_line, project, &mut r);
    } else if ext == "sql" || (ext.is_empty() && has_cmd(&["psql", "mysql", "mariadb", "sqlite3", "duckdb", "sqlcmd", "cockroach"])) {
        inspect_sql(text, project, &mut r);
    } else if ext == "ipynb" {
        inspect_notebook(text, project, &mut r);
    } else if ext == "awk" || shebang.contains("awk") {
        inspect_shell(&format!("awk {}", quoted(text)), true, false, project, &mut r);
    } else if matches!(ext.as_str(), "ps1" | "psm1" | "bat" | "cmd") || shebang.contains("pwsh") || shebang.contains("powershell") {
        inspect_shell(text, false, false, project, &mut r);
    } else if let Some(p) = prog {
        inspect_code(p, text, project, &mut r);
    } else {
        inspect_shell(text, true, true, project, &mut r);
    }
    r
}

fn inspect_shell(src: &str, bash: bool, follow: bool, project: &Path, report: &mut ScriptReport) {
    let clean = code::strip_comments(src, true, false, false, false);
    if clean.trim().is_empty() {
        return;
    }
    if own::changes_eva_in(&clean) {
        merge_finding(&mut report.findings, Finding::ask(reason::EVA_BY_CODE));
    }
    analyze_into(src, bash, false, project, report);
    let expanded = clean.replace("${HOME}", "~").replace("$HOME", "~").replace("$USERPROFILE", "~");
    if expanded.split(|c: char| c.is_whitespace() || ";|&()<>\"'`".contains(c))
        .map(|t| t.split_once('=').map_or(t, |(_, v)| v).trim_start_matches('@'))
        .any(is_extra_secret)
    {
        merge_finding(&mut report.findings, Finding::ask(reason::SECRETS));
    }
    if follow && bash && report.inner_commands.len() < MAX_INNER {
        report.inner_commands.push(clean);
    }
}

fn inspect_code(program: &str, text: &str, project: &Path, report: &mut ScriptReport) {
    let is_py = program == "python";
    let is_js = program == "node";
    let clean = code::strip_comments(
        text,
        matches!(program, "python" | "ruby" | "perl" | "php"),
        matches!(program, "node" | "php"),
        program == "lua",
        is_py,
    );
    if clean.trim().is_empty() {
        return;
    }
    if own::changes_eva_in(&clean) {
        merge_finding(&mut report.findings, Finding::ask(reason::EVA_BY_CODE));
    }

    // Model the script as the inline form of the same interpreter so the single set of rules in
    // `judge::analyze` covers secrets, startup/settings writes, cloud metadata, HTTP writes,
    // Eva-changing commands, and started subcommands.
    let (bin, flag) = if is_py { ("python3", "-c") } else { (program, "-e") };
    let inline = format!("{bin} {flag} {}", quoted(&clean));
    let low = clean.to_ascii_lowercase();
    let has_db_call = ["execute(", "executemany(", "executescript(", "query(", "raw(", ".exec(", "drop_database(", "dropdatabase("]
        .iter()
        .any(|k| low.contains(k));
    analyze_into(&inline, true, !has_db_call, project, report);

    let started = code::started(program, &clean);
    if !started.all {
        merge_finding(&mut report.findings, Finding::ask(reason::RUNS_CODE));
    }
    for cmd in started.lines {
        if !cmd.contains(|c: char| c.is_control() && c != '\n') && report.inner_commands.len() < MAX_INNER {
            report.inner_commands.push(cmd);
        }
    }
    for cmd in code::file_commands(&clean) {
        inspect_shell(&cmd, true, false, project, report);
    }

    if clean.contains("fd00:ec2::254") || dumps_env(&clean) {
        merge_finding(&mut report.findings, Finding::ask(reason::PRINTS_KEY));
    }
    if code::path_literals(&clean).iter().any(|s| is_extra_secret(s)) {
        merge_finding(&mut report.findings, Finding::ask(reason::SECRETS));
    }

    let has_git = ["import git", "from git ", "gitpython", "pygit2", "dulwich", "simple-git", "isomorphic-git"].iter().any(|k| clean.contains(k));
    let has_mail = ["smtplib", "nodemailer", "sendgrid", "postmark", "resend"].iter().any(|k| clean.contains(k));
    for (at, word) in code::code_words(&clean, is_py, is_js) {
        let before = clean[..at].trim_end_matches([' ', '\t']);
        let rest = clean[at + word.len()..].trim_start_matches([' ', '\t']);
        if !rest.starts_with('(') {
            continue;
        }
        let is_method = before.ends_with('.');
        match word.as_str() {
            "__import__" | "import_module" => merge_finding(&mut report.findings, Finding::ask(reason::RUNS_CODE)),
            "eval" if !is_method => merge_finding(&mut report.findings, Finding::ask(reason::RUNS_CODE)),
            "exec" if !is_method && is_py => merge_finding(&mut report.findings, Finding::ask(reason::RUNS_CODE)),
            "Function" if before.ends_with("new") => merge_finding(&mut report.findings, Finding::ask(reason::RUNS_CODE)),
            "sendmail" | "send_message" | "sendMail" => merge_finding(&mut report.findings, irrev(reason::SEND)),
            "SMTP" | "SMTP_SSL" if has_mail => merge_finding(&mut report.findings, irrev(reason::SEND)),
            "push" if is_method && has_git => {
                let tail = &rest[..rest.find(')').unwrap_or(rest.len())];
                let r = if tail.contains("force") || tail.contains("-f") { reason::FORCE_PUSH } else { reason::PUSH };
                merge_finding(&mut report.findings, Finding { reason: r, irreversible: r == reason::FORCE_PUSH, session_allow_key: None });
            }
            "getenv" => {
                let arg = &rest[1..rest.find(')').unwrap_or(rest.len())];
                if arg.split(['"', '\'']).any(is_secret_env) {
                    merge_finding(&mut report.findings, Finding::ask(reason::PRINTS_KEY));
                }
            }
            _ => {}
        }
    }
}

fn is_secret_env(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    ["SECRET", "PASSWORD", "PASSWD", "API_KEY", "APIKEY", "ACCESS_KEY", "PRIVATE_KEY"].iter().any(|k| u.contains(k))
        || u == "TOKEN"
        || u.ends_with("_TOKEN")
}

fn dumps_env(clean: &str) -> bool {
    for needle in ["os.environ", "process.env"] {
        for (at, _) in clean.match_indices(needle) {
            let after = clean[at + needle.len()..].trim_start();
            if let Some(rest) = after.strip_prefix('[') {
                if rest[..rest.find(']').unwrap_or(rest.len())].split(['"', '\'']).any(is_secret_env) {
                    return true;
                }
            } else if needle == "os.environ" && after.starts_with(".get(") {
                if after[5..after.find(')').unwrap_or(after.len())].split(['"', '\'']).any(is_secret_env) {
                    return true;
                }
            } else if needle == "process.env" && after.starts_with('.') {
                let prop: String = after[1..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if is_secret_env(&prop) {
                    return true;
                }
            } else {
                return true;
            }
        }
    }
    false
}

fn cmd_args<'a>(line: &'a str, programs: &[&str]) -> Vec<Vec<&'a str>> {
    line.split([';', '|', '&', '\n']).filter_map(|seg| {
        let w: Vec<&str> = seg.split_whitespace().collect();
        let pos = w.iter().position(|t| programs.contains(&t.rsplit(['/', '\\']).next().unwrap_or(t)))?;
        Some(w[pos + 1..].to_vec())
    }).collect()
}

fn inspect_make(text: &str, command_line: &str, is_just: bool, project: &Path, report: &mut ScriptReport) {
    let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut rules: HashMap<&str, (Vec<&str>, Vec<String>)> = HashMap::new();
    let (mut first, mut active) = (None, Vec::<&str>::new());

    for line in joined.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') { continue; }
        if (line.starts_with('\t') || (is_just && line.starts_with(' '))) && !active.is_empty() {
            let cmd = trimmed.trim_start_matches(['@', '-', '+']).trim().replace("$$", "$");
            for &t in &active { rules.entry(t).or_default().1.push(cmd.clone()); }
            continue;
        }
        active.clear();
        let mut from = 0;
        while let Some(pos) = [line[from..].find("$(shell "), line[from..].find("${shell ")].into_iter().flatten().min() {
            let start = from + pos + 8;
            let (open, close) = if line.as_bytes()[from + pos + 1] == b'(' { ('(', ')') } else { ('{', '}') };
            let (mut d, mut end) = (1usize, line.len());
            for (off, c) in line[start..].char_indices() {
                if c == open { d += 1; } else if c == close { d -= 1; if d == 0 { end = start + off; break; } }
            }
            inspect_shell(&line[start..end], true, true, project, report);
            from = (end + 1).min(line.len());
        }
        if let Some((l, r)) = line.split_once("!=") { if !l.contains(':') { inspect_shell(r, true, true, project, report); continue; } }
        if line.split_once(":=").or_else(|| line.split_once('=')).is_some_and(|(l, _)| !l.contains(':')) { continue; }
        if let Some((l, r)) = line.split_once(':') {
            let targets: Vec<&str> = l.split_whitespace().map(|s| s.split('(').next().unwrap_or(s)).collect();
            let deps: Vec<&str> = r.split('#').next().unwrap_or("").split_whitespace().collect();
            for &t in &targets {
                if first.is_none() && !t.starts_with('.') { first = Some(t); }
                rules.entry(t).or_default().0.extend(&deps);
            }
            active = targets;
        }
    }

    let mut wanted = Vec::new();
    for args in cmd_args(command_line, &["make", "gmake", "just"]) {
        let mut i = 0;
        while i < args.len() {
            if matches!(args[i], "-f" | "-C" | "-j" | "-I" | "-o" | "-W" | "--file" | "--directory") { i += 2; continue; }
            if !args[i].starts_with('-') && !args[i].contains('=') { wanted.push(args[i].trim_matches(['"', '\''])); }
            i += 1;
        }
    }
    let seeds: Vec<&str> = if wanted.is_empty() { first.into_iter().collect() }
        else if wanted.iter().all(|t| rules.contains_key(t)) { wanted }
        else { rules.keys().copied().collect() };
    let (mut seen, mut q) = (HashSet::new(), VecDeque::from(seeds));
    while let Some(t) = q.pop_front() {
        if !seen.insert(t) { continue; }
        if seen.len() > MAX_INNER {
            merge_finding(&mut report.findings, Finding::ask(reason::UNREADABLE));
            break;
        }
        if let Some((deps, cmds)) = rules.get(t) {
            for c in cmds { inspect_shell(c, true, true, project, report); }
            for &d in deps { if rules.contains_key(d) { q.push_back(d); } }
        }
    }
}

fn inspect_package_json(text: &str, command_line: &str, project: &Path, report: &mut ScriptReport) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text) else {
        merge_finding(&mut report.findings, Finding::ask(reason::UNREADABLE));
        return;
    };
    let Some(scripts) = val.get("scripts").and_then(|s| s.as_object()) else { return };
    let names_in = |line: &str| -> Vec<String> {
        let mut out = Vec::new();
        for raw in cmd_args(line, &["npm", "pnpm", "yarn", "bun"]) {
            let args: Vec<&str> = raw.into_iter().take_while(|t| *t != "--").filter(|t| !t.starts_with('-')).collect();
            match args.as_slice() {
                ["run" | "run-script", n, ..] => out.push((*n).into()),
                ["test" | "t", ..] => out.push("test".into()),
                ["start" | "stop" | "restart", ..] => out.push(args[0].into()),
                ["install" | "i" | "ci" | "add", ..] => out.extend(["install".into(), "prepare".into()]),
                [first, ..] if scripts.contains_key(*first) => out.push((*first).into()),
                _ => {}
            }
        }
        out
    };
    let (mut q, mut visited) = (VecDeque::from(names_in(command_line)), HashSet::new());
    while let Some(name) = q.pop_front() {
        for hook in [format!("pre{name}"), name.clone(), format!("post{name}")] {
            if !visited.insert(hook.clone()) { continue; }
            if visited.len() > MAX_INNER {
                merge_finding(&mut report.findings, Finding::ask(reason::UNREADABLE));
                return;
            }
            if let Some(cmd) = scripts.get(&hook).and_then(|v| v.as_str()) {
                inspect_shell(cmd, true, true, project, report);
                q.extend(names_in(cmd));
            }
        }
    }
}

fn inspect_sql(text: &str, project: &Path, report: &mut ScriptReport) {
    let clean = code::strip_comments(text, false, false, true, false);
    if own::changes_eva_in(&clean) {
        merge_finding(&mut report.findings, Finding::ask(reason::EVA_BY_CODE));
    }
    for line in clean.lines() {
        let t = line.trim();
        if let Some(cmd) = t.strip_prefix("\\!").or_else(|| t.strip_prefix(".shell ")).or_else(|| t.strip_prefix(".system ")) {
            inspect_shell(cmd, true, true, project, report);
        }
    }
    let (mut no_str, mut in_q) = (String::with_capacity(clean.len()), false);
    for c in clean.chars() {
        if c == '\'' { in_q = !in_q; no_str.push(' '); } else { no_str.push(if in_q { ' ' } else { c }); }
    }
    let collapsed = no_str.to_ascii_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    if SQL_DROPS.iter().any(|k| collapsed.contains(k)) {
        merge_finding(&mut report.findings, irrev(reason::DATABASE_DROP));
    }
}

fn inspect_notebook(text: &str, project: &Path, report: &mut ScriptReport) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text) else {
        merge_finding(&mut report.findings, Finding::ask(reason::UNREADABLE));
        return;
    };
    let mut py = String::new();
    for cell in val.get("cells").and_then(|c| c.as_array()).into_iter().flatten()
        .filter(|c| c.get("cell_type").and_then(|v| v.as_str()) == Some("code"))
    {
        let src: String = match cell.get("source") {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).collect(),
            _ => continue,
        };
        for line in src.lines() {
            if let Some(sh) = line.trim_start().strip_prefix('!') {
                inspect_shell(sh, true, true, project, report);
            } else {
                py.push_str(line);
                py.push('\n');
            }
        }
    }
    if !py.trim().is_empty() {
        inspect_code("python", &py, project, report);
    }
}
