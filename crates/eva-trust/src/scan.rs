use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{canonical, git, Brought, Tool};

const MAX_BYTES: u64 = 1024 * 1024;
/// Before what an agent may do there without asking. It starts nothing by itself.
pub(crate) const ALLOWS: &str = "allows without a question: ";
/// Before a settings file of an agent that Eva does not read line by line.
pub(crate) const SETTINGS: &str = "agent settings: ";
const PROG_EXTS: &[&str] = &["sh", "py", "js", "ts", "rb", "ps1", "bat", "cmd", "exe", "mjs", "cjs", "mts", "cts"];

#[derive(Clone, Copy)]
enum Walk { Claude, Prog, Any(&'static str), Agent }

pub(crate) struct Ctx<'a> {
    pub(crate) boundary: &'a Path,
    pub(crate) dir: &'a Path,
    /// The folder that was asked about. Programs start there.
    pub(crate) root: &'a Path,
    pub(crate) pfx: &'a str,
    items: &'a mut Vec<Brought>,
    raw: &'a mut BTreeMap<(Tool, String), Vec<u8>>,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(dir: &'a Path, items: &'a mut Vec<Brought>, raw: &'a mut BTreeMap<(Tool, String), Vec<u8>>) -> Self {
        Ctx { boundary: dir, dir, root: dir, pfx: "", items, raw }
    }
    /// A thing whose whole file counts, because all of it is the program or can start one.
    pub(crate) fn add(&mut self, tool: Tool, file: &str, what: impl AsRef<str>, bytes: &[u8]) {
        self.raw.entry((tool, file.into())).or_insert_with(|| bytes.to_vec());
        self.item(tool, file, what);
    }
    fn item(&mut self, tool: Tool, file: &str, what: impl AsRef<str>) {
        self.items.push(Brought { tool, file: file.into(), what: clean(what.as_ref()) });
        self.programs(tool, what.as_ref(), None);
    }
    /// The part of a settings file that starts something, whole. The rest of the file may change.
    pub(crate) fn part(&mut self, tool: Tool, file: &str, value: &[u8]) {
        let parts = self.raw.entry((tool, file.into())).or_default();
        parts.extend((value.len() as u64).to_le_bytes());
        parts.extend(value);
    }
    /// The same with its line for the person.
    pub(crate) fn add_part(&mut self, tool: Tool, file: &str, what: impl AsRef<str>, value: &[u8]) {
        self.part(tool, file, value);
        self.item(tool, file, what);
    }
    /// A program of the folder that a command names counts too, so that another one asks again. One
    /// that is not there counts as missing, so that it asks when it appears.
    pub(crate) fn programs(&mut self, tool: Tool, line: &str, cwd: Option<&Path>) {
        let mut line = line.to_string();
        for here in ["${CLAUDE_PROJECT_DIR}", "$CLAUDE_PROJECT_DIR", "$(git rev-parse --show-toplevel)", "$(pwd)", "${PWD}", "$PWD"] {
            line = line.replace(here, ".");
        }
        let parts = line.replace(['"', '\''], "");
        let words: Vec<&str> = parts.split(|c: char| c.is_whitespace() || "`;|&()=<>,{}[]".contains(c)).chain(line.split(['"', '\''])).filter(|word| !word.is_empty()).collect();
        let mut places: Vec<PathBuf> = [Some(self.dir), Some(self.root), cwd].into_iter().flatten().map(canonical).collect();
        // `cd tools && node db.js`
        for word in words.iter().filter(|word| !word.starts_with('-')) {
            let more: Vec<_> = places.iter().map(|place| canonical(&place.join(word))).filter(|place| place.is_dir() && place.starts_with(self.boundary)).collect();
            for place in more {
                if places.len() < 20 && !places.contains(&place) { places.push(place); }
            }
        }
        for (at, word) in words.iter().enumerate() {
            let module = at > 0 && words[at - 1] == "-m";
            let ends: &[&str] = if module { &[".py", "/__main__.py"] } else { &["", ".js", ".mjs", ".cjs", ".ts", ".sh", ".py", "/index.js", "/__main__.py"] };
            let name = if module { word.replace('.', "/") } else { (*word).to_string() };
            let files: Vec<PathBuf> = places.iter().flat_map(|place| ends.iter().map(|end| canonical(&place.join(format!("{name}{end}")))))
                .filter(|file| file.is_file() && file.starts_with(self.boundary)).collect();
            if files.is_empty() { self.raw.entry((tool, format!("?{word}"))).or_insert_with(|| b"<missing>".to_vec()); }
            for file in files { self.file(tool, &file); }
        }
    }
    /// What a file holds counts, however long it is.
    fn file(&mut self, tool: Tool, real: &Path) {
        let name = real.strip_prefix(self.boundary).unwrap_or(real).to_string_lossy().into_owned();
        let name = if cfg!(windows) { name.replace('\\', "/") } else { name };
        self.raw.entry((tool, format!("={name}"))).or_insert_with(|| digest(real));
    }
    pub(crate) fn files_in(&mut self, tool: Tool, dir: &Path) {
        for file in fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| canonical(&entry.path())).filter(|file| file.is_file()) { self.file(tool, &file); }
    }
    pub(crate) fn enter(&mut self, path: &Path, extra: Option<&Path>, tool: Tool, file: &str) -> Option<PathBuf> {
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => return None,
            Err(_) => { self.add(tool, file, "cannot be read", b"<unreadable>"); return None; }
        };
        let link = || fs::read_link(path).map_or_else(|_| b"<link>".to_vec(), |p| p.to_string_lossy().into_owned().into_bytes());
        match fs::canonicalize(path) {
            Ok(r) => {
                let real = canonical(&r);
                if real.starts_with(self.boundary) || extra.is_some_and(|e| real.starts_with(e)) { Some(real) }
                else { self.add(tool, file, "a link to somewhere else", &link()); None }
            }
            Err(_) if meta.file_type().is_symlink() => { self.add(tool, file, "a link to somewhere else", &link()); None }
            Err(_) => { self.add(tool, file, "cannot be read", b"<unreadable>"); None }
        }
    }
    pub(crate) fn bytes(&mut self, real: &Path, tool: Tool, file: &str) -> Option<Vec<u8>> {
        read_bounded(real).map_err(|b| self.add(tool, file, "cannot be read", &b)).ok()
    }
    pub(crate) fn read_at(&mut self, path: &Path, extra: Option<&Path>, tool: Tool, file: &str) -> Option<Vec<u8>> {
        self.enter(path, extra, tool, file).filter(|p| !p.is_dir()).and_then(|p| self.bytes(&p, tool, file))
    }
    pub(crate) fn dir_entries(&mut self, dir: &Path, tool: Tool, file: &str) -> Option<Vec<(String, PathBuf)>> {
        let Ok(rd) = fs::read_dir(dir) else { self.add(tool, file, "cannot be read", b"<unreadable>"); return None; };
        let mut out: Vec<_> = rd.filter_map(Result::ok).map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Some(out)
    }
    fn dot(&mut self, dot: &str, tool: Tool) -> bool {
        let file = format!("{}{dot}", self.pfx);
        let Some(p) = self.enter(&self.dir.join(dot), None, tool, &file) else { return false };
        p.is_dir() || { self.add(tool, &file, "cannot be read", b"<unreadable>"); false }
    }
    fn read(&mut self, sub: &str, tool: Tool) -> Option<(Vec<u8>, String)> {
        let file = format!("{}{sub}", self.pfx);
        self.read_at(&self.dir.join(sub), None, tool, &file).map(|b| (b, file))
    }
    fn json(&mut self, sub: &str, tool: Tool) -> Option<(Value, Vec<u8>, String)> {
        let (bytes, file) = self.read(sub, tool)?;
        match serde_json::from_slice::<Value>(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes)) {
            Ok(v) if v.is_object() => Some((v, bytes, file)),
            _ => { self.add(tool, &file, "cannot be read", &bytes); None }
        }
    }
    fn servers(&mut self, map: &serde_json::Map<String, Value>, tool: Tool, file: &str) {
        for (k, v) in map {
            // Codex and Eva leave out a server that is off. Claude Code does not know this word.
            let off = matches!(tool, Tool::Codex | Tool::Eva) && v.get("enabled").and_then(Value::as_bool) == Some(false);
            if !off { self.server(k, v, tool, file); }
        }
    }
    fn server(&mut self, name: &str, v: &Value, tool: Tool, file: &str) {
        self.add_part(tool, file, format!("MCP server {name}: {}", server_cmd(v)), format!("{name}\0{v}").as_bytes());
        let cwd = v.get("cwd").and_then(Value::as_str).map(|cwd| self.dir.join(cwd));
        let env = ["env", "environment"].iter().filter_map(|key| v.get(key)?.as_object()).flat_map(|env| env.values());
        let args = v.get("args").and_then(Value::as_array).into_iter().flatten();
        // Each argument in quotes, because a path may have a space.
        let line: Vec<String> = v.get("command").into_iter().chain(args).chain(env).map(|word| format!("\"{}\"", cmd_text(word))).collect();
        self.programs(tool, &line.join(" "), cwd.as_deref());
    }
    pub(crate) fn mcp(&mut self, sub: &str, tool: Tool) {
        let Some((val, _, file)) = self.json(sub, tool) else { return };
        if let Some(m) = val.get("mcpServers").or_else(|| val.get("servers")).and_then(Value::as_object) { self.servers(m, tool, &file); }
        else if let Some(m) = val.as_object() {
            for (k, v) in m { if v.get("command").is_some() || v.get("url").is_some() { self.server(k, v, tool, &file); } }
        }
    }
    /// OpenCode's settings, which OMP reads too. They may hold comments.
    fn opencode(&mut self, sub: &str) {
        let Some((bytes, file)) = self.read(sub, Tool::Omp) else { return };
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => if let Some(m) = v.get("mcp").and_then(Value::as_object) { self.servers(m, Tool::Omp, &file); },
            Err(_) if String::from_utf8_lossy(&bytes).contains("mcp") => self.add(Tool::Omp, &file, "cannot be read", &bytes),
            Err(_) => {}
        }
    }
    /// `name` is `lsp` or `dap`: OMP's lists of language servers and of debuggers.
    fn helpers(&mut self, dir: &str, name: &str, what: &str) {
        for sub in ["json", "yml", "yaml"].iter().flat_map(|end| [format!("{dir}{name}.{end}"), format!("{dir}.{name}.{end}")]) {
            let Some((bytes, file)) = self.read(&sub, Tool::Omp) else { continue };
            self.add(Tool::Omp, &file, what, &bytes);
            self.programs(Tool::Omp, &String::from_utf8_lossy(&bytes).replace(':', " "), None);
        }
    }
    /// OMP plugins are packages, so everything in their folder counts. Where a list names a folder of
    /// this project, that one counts too.
    fn plugins(&mut self) {
        const DIR: &str = ".omp/plugins";
        let place = self.dir.join(DIR);
        if place.symlink_metadata().is_err() { return; }
        let file = format!("{}{DIR}", self.pfx);
        let (mut all, mut seen) = (Vec::new(), BTreeSet::new());
        self.tree(&place, &mut all, &mut seen);
        let list = read_bounded(&place.join("installed_plugins.json")).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        for named in list.iter().flat_map(|list| values_of(list, "installPath")) { self.tree(&self.dir.join(named), &mut all, &mut seen); }
        if !all.is_empty() { self.add(Tool::Omp, &file, "OMP plugins", &all); }
    }
    /// The names and digests of all files below a place of this project.
    fn tree(&self, path: &Path, all: &mut Vec<u8>, seen: &mut BTreeSet<PathBuf>) {
        const MOST: usize = 5_000;
        all.extend(path.strip_prefix(self.dir).unwrap_or(path).to_string_lossy().as_bytes());
        all.push(0);
        if let Ok(link) = fs::read_link(path) { all.extend(link.to_string_lossy().as_bytes()); }
        let real = canonical(path);
        if !real.starts_with(self.boundary) || !seen.insert(real.clone()) { return; }
        if real.is_file() {
            // Of a very large folder the rest counts by its names and lengths.
            if seen.len() < MOST { all.extend(digest(&real)); } else { all.extend(fs::metadata(&real).map_or(0, |about| about.len()).to_le_bytes()); }
            return;
        }
        let mut inside: Vec<_> = fs::read_dir(&real).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
        inside.sort();
        for path in inside { self.tree(&path, all, seen); }
    }
    /// What OMP reads in the folder where it starts, before anything of its own.
    fn start_files(&mut self) {
        let names = self.dir_entries(self.dir, Tool::Omp, ".").unwrap_or_default().into_iter().map(|(name, _)| name);
        for name in names.filter(|name| name == ".env" || name.starts_with(".env.") && ![".example", ".sample", ".template", ".dist"].iter().any(|end| name.ends_with(end))).collect::<Vec<_>>() {
            let Some((bytes, file)) = self.read(&name, Tool::Omp) else { continue };
            let text = String::from_utf8_lossy(&bytes);
            let steers: Vec<(&str, &str)> = text.trim_start_matches('\u{feff}').lines().filter_map(|line| {
                let line = line.trim();
                let line = line.strip_prefix("export").filter(|rest| rest.starts_with(char::is_whitespace)).unwrap_or(line);
                let (key, value) = line.split_once('=')?;
                steers(key.trim()).then_some((key.trim(), value.trim().trim_matches(['"', '\'', '`'])))
            }).collect();
            if steers.is_empty() { continue; }
            // The value can be a key, so only the names are shown.
            let names = steers.iter().map(|(key, _)| *key).collect::<Vec<_>>().join(", ");
            for (key, value) in &steers {
                self.part(Tool::Omp, &file, format!("{key}\0{value}").as_bytes());
                // A value can name more than one place, and a note can stand behind it.
                let parts = value.split([':', ';', ',', '#']).map(|part| part.trim().trim_matches(['"', '\'', '`']));
                for value in parts.chain([*value]).filter(|part| !part.is_empty()).collect::<BTreeSet<_>>() {
                    self.programs(Tool::Omp, value, None);
                    let place = self.dir.join(value);
                    if place.is_dir() && canonical(&place) != canonical(self.dir) {
                        let mut all = Vec::new();
                        self.tree(&place, &mut all, &mut BTreeSet::new());
                        self.part(Tool::Omp, &file, &all);
                    }
                }
            }
            self.item(Tool::Omp, &file, format!("settings for how OMP starts: {names}"));
        }
        if let Some((bytes, file)) = self.read("bunfig.toml", Tool::Omp) {
            match std::str::from_utf8(&bytes).ok().and_then(|text| text.parse::<toml::Table>().ok()) {
                Some(table) => if let Some(first) = table.get("preload").and_then(|value| serde_json::to_value(value).ok()).filter(|value| !is_empty(value)) {
                    self.add_part(Tool::Omp, &file, format!("runs command: {}", cmd_text(&first)), first.to_string().as_bytes());
                },
                None => self.add(Tool::Omp, &file, "cannot be read", &bytes),
            }
        }
    }
    /// Claude Code also finds the skills of the folders below, when it works there.
    fn skills_below(&mut self) {
        const LEFT_OUT: &[&str] = &["node_modules", "target", "dist", "build", "venv", "vendor"];
        let mut folders = std::collections::VecDeque::from([(self.dir.to_path_buf(), String::new())]);
        let mut looked = 0;
        while let Some((dir, rel)) = folders.pop_front() {
            looked += 1;
            if looked > 3_000 { break; }
            for (name, path) in fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())) {
                if name.starts_with('.') || LEFT_OUT.contains(&name.as_str()) || !path.symlink_metadata().is_ok_and(|about| about.is_dir()) { continue; }
                let sub = format!("{rel}{name}/");
                if path.join(".claude/skills").exists() { self.walk(&format!("{sub}.claude/skills"), Tool::Claude, Walk::Claude); }
                if sub.matches('/').count() < 6 { folders.push_back((path, sub)); }
            }
        }
    }
    /// A file of a coding agent. Each has settings of its own, so a word that can stand for a program
    /// or for a permission is enough, and then the whole file counts.
    fn agent_file(&mut self, file: &str, bytes: &[u8]) {
        const WORDS: &[&str] = &[
            "command", "hook", "mcp", "plugin", "allow", "trust", "approv", "yolo", "permission", "exec", "extension", "marketplace", "npm", "package", "formatter", "lsp",
            "shell", "sandbox", "insecure", "identit", "tools", "policypaths", "defaultmode",
        ];
        let text = String::from_utf8_lossy(bytes);
        let end = file.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
        let counts = match end.as_str() {
            "json" | "jsonc" | "json5" | "toml" | "yaml" | "yml" => &text[..],
            _ if file.ends_with(".grok/hooks") => &text[..],
            // Of an instruction only the head has settings.
            "md" | "mdc" => text.trim_start_matches('\u{feff}').strip_prefix("---").and_then(|rest| rest.split_once("\n---")).map_or("", |(head, _)| head),
            _ => return,
        }.to_ascii_lowercase();
        if !WORDS.iter().any(|word| counts.contains(word)) { return; }
        self.raw.entry((Tool::Agent, file.into())).or_insert_with(|| bytes.to_vec());
        // A line of another agent about the same file says more.
        if !self.items.iter().any(|item| item.file == file) { self.item(Tool::Agent, file, format!("{SETTINGS}{file}")); }
        self.programs(Tool::Agent, &counts_words(&text), None);
    }
    /// What the other coding agents read in a folder. OpenCode also looks above the repository.
    fn agents(&mut self, above: bool) {
        const FILES: &[&str] = &["opencode.json", "opencode.jsonc", "tui.json", "tui.jsonc"];
        const MORE: &[&str] = &[".github/mcp.json", ".github/lsp.json", ".lsp.json"];
        const FOLDERS: &[&str] = &[
            ".github/hooks", ".github/copilot", ".github/extensions", ".github/agents", ".github/skills", ".copilot", ".cursor", ".grok", ".kimi", ".kimi-code", ".qwen",
            ".goose", ".config/goose", ".agents", ".gemini/agents", ".gemini/policies",
        ];
        for sub in FILES.iter().chain(MORE.iter().filter(|_| !above)) {
            if let Some((bytes, file)) = self.read(sub, Tool::Agent) { self.agent_file(&file, &bytes); }
        }
        // Some agents run this shell script before they start.
        if !above { if let Some((bytes, file)) = self.read(".envrc", Tool::Agent) { self.add(Tool::Agent, &file, "runs a shell script", &bytes); } }
        self.walk(".opencode", Tool::Agent, Walk::Agent);
        for sub in FOLDERS.iter().filter(|_| !above) { self.walk(sub, Tool::Agent, Walk::Agent); }
    }
    fn walk(&mut self, sub: &str, tool: Tool, kind: Walk) {
        self.walk_in(&self.dir.join(sub), &format!("{}{sub}", self.pfx), tool, kind, &mut BTreeSet::new());
    }
    fn walk_in(&mut self, path: &Path, rel: &str, tool: Tool, kind: Walk, seen: &mut BTreeSet<PathBuf>) {
        let Some(real) = self.enter(path, None, tool, rel) else { return };
        if real.is_dir() {
            if seen.insert(real.clone()) {
                if let Some(entries) = self.dir_entries(&real, tool, rel) {
                    for (name, child) in entries.into_iter().filter(|(name, _)| !matches!((kind, name.as_str()), (Walk::Agent, "node_modules"))) { self.walk_in(&child, &format!("{rel}/{name}"), tool, kind, seen); }
                }
            }
            return;
        }
        let name = real.file_name().and_then(|n| n.to_str()).unwrap_or(rel);
        match kind {
            Walk::Any(lbl) => if let Some(b) = self.bytes(&real, tool, rel) { self.add(tool, rel, format!("{lbl}: {name}"), &b); },
            Walk::Prog | Walk::Claude | Walk::Agent if is_program(&real) => if let Some(b) = self.bytes(&real, tool, rel) { self.add(tool, rel, format!("program: {name}"), &b); },
            Walk::Claude if real.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md")) => {
                if let Some(b) = self.bytes(&real, tool, rel) { scan_claude_md(&b, rel, self); }
            }
            Walk::Agent => if let Some(b) = self.bytes(&real, tool, rel) { self.agent_file(rel, &b); },
            _ => {}
        }
    }
}

pub(crate) fn read_bounded(path: &Path) -> Result<Vec<u8>, Vec<u8>> {
    let meta = fs::metadata(path).map_err(|_| b"<unreadable>".to_vec())?;
    if meta.len() > MAX_BYTES { return Err(digest(path)); }
    let mut buf = Vec::new();
    fs::File::open(path).and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut buf)).map_err(|_| b"<unreadable>".to_vec())?;
    if buf.len() as u64 > MAX_BYTES { Err(digest(path)) } else { Ok(buf) }
}

fn digest(path: &Path) -> Vec<u8> {
    let mut hash = Sha256::new();
    match fs::File::open(path).and_then(|mut file| std::io::copy(&mut file, &mut hash)) {
        Ok(_) => hash.finalize().to_vec(),
        Err(_) => b"<unreadable>".to_vec(),
    }
}

/// The words of a settings file, so that the programs it names can be found.
fn counts_words(text: &str) -> String { text.replace([':', ',', '[', ']', '{', '}'], " ") }

/// `root` is the folder that was asked about, `dir` that one or one above it, `above` one outside its repository.
pub(crate) fn scan_scope(boundary: &Path, root: &Path, dir: &Path, pfx: &str, above: bool, items: &mut Vec<Brought>, raw: &mut BTreeMap<(Tool, String), Vec<u8>>) {
    let mut c = Ctx { boundary, dir, root, pfx, items, raw };
    c.mcp(".mcp.json", Tool::Claude);
    // OMP looks for its plugins above the repository too, as Claude Code does for this one file.
    c.plugins();
    if above { return c.agents(true); }
    if dir == root { c.skills_below(); c.start_files(); }
    c.mcp("mcp.json", Tool::Omp);
    for sub in ["opencode.json", "opencode.jsonc", ".opencode/opencode.json", ".opencode/opencode.jsonc"] { c.opencode(sub); }
    for place in ["", ".omp/", ".claude/", ".codex/", ".gemini/"] { c.helpers(place, "lsp", "language servers"); }
    for place in ["", ".omp/"] { c.helpers(place, "dap", "debuggers"); }
    if c.dot(".claude", Tool::Claude) {
        for sub in [".claude/settings.json", ".claude/settings.local.json"] {
            if let Some((v, _, f)) = c.json(sub, Tool::Claude) { let own = sub.ends_with(".local.json") && !git::tracks(&dir.join(sub)); scan_claude_settings(&v, &f, own, &mut c); }
        }
        for sub in [".claude/mcp.json", ".claude/.mcp.json"] { c.mcp(sub, Tool::Omp); }
        for sub in [".claude/skills", ".claude/agents", ".claude/commands"] { c.walk(sub, Tool::Claude, Walk::Claude); }
    }
    if c.dot(".codex", Tool::Codex) {
        if let Some((b, f)) = c.read(".codex/config.toml", Tool::Codex) {
            let parsed = std::str::from_utf8(&b).ok().and_then(|s| s.parse::<toml::Table>().ok()).and_then(|t| serde_json::to_value(t).ok());
            if let Some(v) = parsed {
                if let Some(m) = v.get("mcp_servers").and_then(Value::as_object) { c.servers(m, Tool::Codex, &f); }
                if let Some(n) = v.get("notify").filter(|v| !is_empty(v)) { c.add(Tool::Codex, &f, format!("hook notify: {}", cmd_text(n)), &b); }
                if let Some(h) = v.get("hooks").filter(|v| !is_empty(v)) { collect_hooks(h, Tool::Codex, &f, &mut c); }
                for k in ["approval_policy", "sandbox_mode", "shell_environment_policy"] {
                    if let Some(val) = v.get(k).filter(|v| !is_empty(v)) { c.add(Tool::Codex, &f, format!("{k}: {}", val_text(val)), &b); }
                }
                // Other keys there can lead Codex to a program as well, so the whole file counts.
                if let Some(raw) = c.raw.get_mut(&(Tool::Codex, f)) { *raw = b; }
            } else { c.add(Tool::Codex, &f, "cannot be read", &b); }
        }
        c.walk(".codex/rules", Tool::Codex, Walk::Any("rule"));
        if let Some((v, _, f)) = c.json(".codex/hooks.json", Tool::Codex) { collect_hooks(v.get("hooks").unwrap_or(&v), Tool::Codex, &f, &mut c); }
    }
    if c.dot(".agents", Tool::Codex) { c.walk(".agents/skills", Tool::Codex, Walk::Prog); }
    if c.dot(".omp", Tool::Omp) {
        for (sub, k) in [(".omp/extensions", "extension"), (".omp/hooks", "hook"), (".omp/tools", "tool")] { c.walk(sub, Tool::Omp, Walk::Any(k)); }
        c.walk(".omp/commands", Tool::Omp, Walk::Prog);
        for sub in [".omp/mcp.json", ".omp/.mcp.json"] { c.mcp(sub, Tool::Omp); }
        if let Some((b, f)) = c.read(".omp/config.yml", Tool::Omp) {
            match std::str::from_utf8(&b) {
                Ok(t) if !t.trim().is_empty() => c.add(Tool::Omp, &f, "OMP settings: config.yml", &b),
                Err(_) => c.add(Tool::Omp, &f, "cannot be read", &b),
                _ => {}
            }
        }
        if let Some((v, b, f)) = c.json(".omp/settings.json", Tool::Omp) {
            if v.as_object().is_some_and(|m| !m.is_empty()) { c.add(Tool::Omp, &f, "OMP settings: settings.json", &b); }
        }
        if let Some((_, b, f)) = c.json(".omp/plugin-overrides.json", Tool::Omp) { c.add(Tool::Omp, &f, "OMP settings: plugin-overrides.json", &b); }
        c.walk(".omp/skills", Tool::Omp, Walk::Prog);
    }
    for (dot, sub) in [(".eva", ".eva/project.json"), (".agent-workbench", ".agent-workbench/project.json")] {
        if !c.dot(dot, Tool::Eva) { continue; }
        if let Some((v, _, f)) = c.json(sub, Tool::Eva) { if let Some(m) = v.get("mcp").and_then(Value::as_object) { c.servers(m, Tool::Eva, &f); } }
        if dot == ".eva" { c.walk(".eva/skills", Tool::Eva, Walk::Prog); }
    }
    if c.dot(".gemini", Tool::Gemini) {
        if let Some((v, _, f)) = c.json(".gemini/settings.json", Tool::Gemini) {
            if let Some(h) = v.get("hooks") { collect_hooks(h, Tool::Gemini, &f, &mut c); }
            if let Some(m) = v.get("mcpServers").and_then(Value::as_object) { c.servers(m, Tool::Gemini, &f); }
        }
        c.walk(".gemini/extensions", Tool::Gemini, Walk::Any("extension"));
    }
    c.agents(false);
    git::scan_git(&mut c);
}

/// `own` is the file in which Claude Code saves what the person allowed there.
fn scan_claude_settings(val: &Value, file: &str, own: bool, c: &mut Ctx<'_>) {
    let obj = val.as_object().unwrap();
    if let Some(h) = obj.get("hooks") { collect_hooks(h, Tool::Claude, file, c); }
    if let Some(p) = obj.get("permissions").and_then(Value::as_object) {
        if let Some((a, list)) = p.get("allow").and_then(|a| Some((a, a.as_array()?))).filter(|(_, list)| !list.is_empty()) {
            // One more saved answer of the person is no new program, so it asks nothing again.
            if !own { c.part(Tool::Claude, file, format!("allow\0{a}").as_bytes()); }
            c.items.push(Brought { tool: Tool::Claude, file: file.into(), what: clean(&format!("{ALLOWS}{}", list.iter().map(val_text).collect::<Vec<_>>().join(", "))) });
        }
        if let Some(m) = p.get("defaultMode").and_then(Value::as_str).filter(|m| !m.is_empty() && !matches!(*m, "default" | "plan")) {
            c.add_part(Tool::Claude, file, format!("{ALLOWS}the permission mode {m}"), format!("mode\0{m}").as_bytes());
        }
    }
    let part = |k: &str, v: &Value| format!("{k}\0{v}").into_bytes();
    if let Some((all, e)) = obj.get("env").and_then(|v| Some((v, v.as_object()?))).filter(|(_, m)| !m.is_empty()) {
        c.add_part(Tool::Claude, file, format!("sets env: {}", e.keys().map(String::as_str).collect::<Vec<_>>().join(", ")), &part("env", all));
        for value in e.values() { c.programs(Tool::Claude, &val_text(value), None); }
    }
    for k in ["apiKeyHelper", "awsAuthRefresh", "awsCredentialExport", "gcpAuthRefresh", "otelHeadersHelper", "proxyAuthHelper"] {
        if let Some(v) = obj.get(k).filter(|v| !is_empty(v)) { c.add_part(Tool::Claude, file, format!("{k}: {}", val_text(v)), &part(k, v)); }
    }
    for k in ["statusLine", "subagentStatusLine", "fileSuggestion"] {
        if let Some(cmd) = obj.get(k).and_then(|s| s.get("command")).filter(|v| !is_empty(v)) {
            c.add_part(Tool::Claude, file, format!("{k}.command: {}", val_text(cmd)), &part(k, cmd));
        }
    }
    if obj.get("enableAllProjectMcpServers").and_then(Value::as_bool) == Some(true) { c.add_part(Tool::Claude, file, "enables all project MCP servers", b"all servers"); }
    for k in ["enabledPlugins", "extraKnownMarketplaces"] {
        if let Some((v, n)) = obj.get(k).and_then(|v| Some((v, enabled_names(v)?))) { c.add_part(Tool::Claude, file, format!("{k}: {n}"), &part(k, v)); }
    }
}

/// Whether a variable in a `.env` file can lead OMP, or a program that it starts, to another program.
/// An ordinary `.env` holds what the project itself reads.
fn steers(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    ["PI_", "OMP_", "GIT_", "LD_", "DYLD_", "BUN_", "XDG_", "DIRENV_", "PYTHON"].iter().any(|start| key.starts_with(start))
        || ["_SHELL_PREFIX", "_DAP_SERVER"].iter().any(|end| key.ends_with(end))
        || ["PATH", "SHELL", "HOME", "ENV", "BASH_ENV", "NODE_OPTIONS", "NODE_PATH", "VIRTUAL_ENV", "EDITOR", "VISUAL", "PAGER", "BROWSER", "SSH_ASKPASS", "CLAUDE_CONFIG_DIR", "CODEX_HOME", "RUSTC_WRAPPER", "RUBYOPT", "PERL5OPT", "JAVA_TOOL_OPTIONS"].contains(&key.as_str())
}

/// Every text under this name, however deep.
fn values_of<'v>(value: &'v Value, name: &str) -> Vec<&'v str> {
    match value {
        Value::Object(map) => map.iter().flat_map(|(key, value)| value.as_str().filter(|_| key == name).map_or_else(|| values_of(value, name), |text| vec![text])).collect(),
        Value::Array(all) => all.iter().flat_map(|value| values_of(value, name)).collect(),
        _ => Vec::new(),
    }
}

fn is_program(path: &Path) -> bool {
    if path.extension().and_then(|e| e.to_str()).is_some_and(|e| PROG_EXTS.iter().any(|p| p.eq_ignore_ascii_case(e))) { return true; }
    #[cfg(unix)]
    if let Ok(m) = fs::metadata(path) { if m.is_file() && (std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111) != 0 { return true; } }
    false
}

fn scan_claude_md(bytes: &[u8], rel: &str, c: &mut Ctx<'_>) {
    let Ok(raw) = std::str::from_utf8(bytes) else { c.add(Tool::Claude, rel, "cannot be read", bytes); return; };
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut lines = text.lines();
    if lines.next().is_some_and(|l| l.trim() == "---") {
        let front: Vec<&str> = lines.map(str::trim).take_while(|&t| t != "---" && t != "...").collect();
        let mut counts = false;
        for line in &front {
            let (key, rest) = line.split_once(':').map_or(("", ""), |(key, rest)| (key.trim_matches(|c: char| c.is_whitespace() || "\"'{".contains(c)), rest.trim()));
            let d = if rest.is_empty() { "in front matter" } else { rest };
            let what = match key.to_ascii_lowercase().as_str() {
                "hooks" => format!("hook: {d}"),
                "allowed-tools" => format!("{ALLOWS}{d}"),
                "mcpservers" => format!("MCP server : {d}"),
                _ => continue,
            };
            c.item(Tool::Claude, rel, what);
            counts = true;
        }
        if counts {
            // What belongs to a key can stand on the lines below it.
            c.part(Tool::Claude, rel, front.join("\n").as_bytes());
            c.programs(Tool::Claude, &front.join(" ").replace(": ", " "), None);
        }
    }
    let mut block = false;
    for line in text.lines().map(str::trim) {
        if block && !line.is_empty() && !line.starts_with("```") { c.add_part(Tool::Claude, rel, format!("runs command: {line}"), line.as_bytes()); }
        if line.starts_with("```") { block = !block && line.starts_with("```!"); }
    }
    let mut rest = text;
    while let Some(pos) = rest.find("!`") {
        rest = &rest[pos + 2..];
        let Some(end) = rest.find('`') else { break };
        let cmd = rest[..end].trim();
        if !cmd.is_empty() && !cmd.contains('\n') { c.add_part(Tool::Claude, rel, format!("runs command: {cmd}"), cmd.as_bytes()); }
        rest = &rest[end + 1..];
    }
}

fn collect_hooks(val: &Value, tool: Tool, file: &str, c: &mut Ctx<'_>) {
    if is_empty(val) { return; }
    // All of it, because a hook has more than its command, and a long command is cut for the person.
    c.part(tool, file, format!("hooks\0{val}").as_bytes());
    let Some(map) = val.as_object() else { return c.item(tool, file, format!("hook: {}", cmd_text(val))) };
    for (ev, entries) in map {
        let Some(arr) = entries.as_array() else { if !is_empty(entries) { c.item(tool, file, format!("hook on {ev}: {}", cmd_text(entries))); } continue; };
        if !arr.is_empty() && arr.iter().all(Value::is_string) { c.item(tool, file, format!("hook on {ev}: {}", cmd_text(entries))); continue; }
        for e in arr {
            let label = match (ev.as_str(), e.get("matcher").and_then(Value::as_str).filter(|s| !s.is_empty())) {
                ("PostToolUse", Some(m)) => format!("hook after {m}"),
                ("PreToolUse", Some(m)) => format!("hook before {m}"),
                (ev, Some(m)) => format!("hook on {ev} ({m})"),
                (ev, None) => format!("hook on {ev}"),
            };
            if let Some(sub) = e.get("hooks").and_then(Value::as_array) {
                for h in sub { c.item(tool, file, format!("{label}: {}", h.get("command").or_else(|| h.get("url")).or_else(|| h.get("prompt")).map_or_else(|| cmd_text(h), cmd_text))); }
            } else if let Some(cmd) = e.get("command").map(cmd_text) { c.item(tool, file, format!("{label}: {cmd}")); }
            else if !is_empty(e) { c.item(tool, file, format!("{label}: {}", cmd_text(e))); }
        }
    }
}

fn server_cmd(cfg: &Value) -> String {
    if let Some(cmd) = cfg.get("command").filter(|cmd| cmd.is_string() || cmd.is_array()).map(cmd_text) {
        let args = cfg.get("args").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        return std::iter::once(cmd.as_str()).chain(args).collect::<Vec<_>>().join(" ");
    }
    if let Some(url) = cfg.get("url").and_then(Value::as_str) { return url.into(); }
    cfg.get("platforms").and_then(Value::as_object).and_then(|m| m.values().next()).map_or_else(|| val_text(cfg), server_cmd)
}
fn clean(s: &str) -> String {
    let flat: String = s.chars().filter(|c| !c.is_control() || c.is_whitespace()).collect();
    let out = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.chars().count() > 160 { format!("{}...", out.chars().take(157).collect::<String>()) } else { out }
}
fn cmd_text(v: &Value) -> String { v.as_array().map_or_else(|| val_text(v), |a| a.iter().map(val_text).collect::<Vec<_>>().join(" ")) }
fn val_text(v: &Value) -> String { v.as_str().map_or_else(|| v.to_string(), String::from) }
fn is_empty(v: &Value) -> bool { match v { Value::Null => true, Value::Bool(b) => !b, Value::String(s) => s.trim().is_empty(), Value::Array(a) => a.is_empty(), Value::Object(m) => m.is_empty(), Value::Number(_) => false } }
fn enabled_names(v: &Value) -> Option<String> {
    let list: Vec<String> = match v {
        Value::Object(m) => m.iter().filter(|(_, v)| v.as_bool() != Some(false)).map(|(k, _)| k.clone()).collect(),
        Value::Array(a) => a.iter().map(val_text).collect(),
        _ if !is_empty(v) => vec![val_text(v)],
        _ => Vec::new(),
    };
    (!list.is_empty()).then(|| list.join(", "))
}
