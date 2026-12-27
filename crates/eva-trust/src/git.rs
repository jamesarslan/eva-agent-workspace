use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::scan::{read_bounded, Ctx};
use crate::{canonical, Brought, Tool};

pub(crate) fn scan_git(c: &mut Ctx<'_>) {
    let rel = format!("{}.git", c.pfx);
    let Some((own, common)) = resolve_git(c, &rel) else { return };
    scan_settings(c, &own, &common, &rel);
    // Git also looks into the submodules.
    let mut modules = vec![(common.join("modules"), format!("{rel}/modules"), 0)];
    while let Some((dir, rel, deep)) = modules.pop() {
        for name in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()) {
            let (sub, rel) = (dir.join(&name), format!("{rel}/{name}"));
            if !sub.is_dir() { continue; }
            if sub.join("HEAD").is_file() {
                scan_settings(c, &sub, &sub, &rel);
                modules.push((sub.join("modules"), format!("{rel}/modules"), deep + 1));
            } else if deep < 4 { modules.push((sub, rel, deep + 1)); }
        }
    }
}

/// What a Git folder without a work tree around it would start. Git takes such a folder for a
/// repository as soon as it works there.
pub(crate) fn bare(dir: &Path) -> Vec<Brought> {
    let (mut items, mut raw) = (Vec::new(), BTreeMap::new());
    scan_settings(&mut Ctx::new(dir, &mut items, &mut raw), dir, dir, ".");
    items
}

pub(crate) fn is_bare(dir: &Path) -> bool {
    dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("refs").is_dir()
}

/// `own` is the Git folder of one work copy, `common` that of all of them.
fn scan_settings(c: &mut Ctx<'_>, own: &Path, common: &Path, rel: &str) {
    for (dir, name) in [(common, "config"), (own, "config.worktree")] {
        let file = format!("{rel}/{name}");
        if let Some(bytes) = c.read_at(&dir.join(name), Some(dir), Tool::Git, &file) { parse_git_config(&bytes, &file, dir, c); }
    }
    let hooks_rel = format!("{rel}/hooks");
    let Some(hooks_dir) = c.enter(&common.join("hooks"), Some(common), Tool::Git, &hooks_rel) else { return };
    if !hooks_dir.is_dir() { c.add(Tool::Git, &hooks_rel, "cannot be read", b"<unreadable>"); return; }
    let Some(entries) = c.dir_entries(&hooks_dir, Tool::Git, &hooks_rel) else { return };
    for (name, path) in entries {
        if name.ends_with(".sample") { continue; }
        let file = format!("{hooks_rel}/{name}");
        if let Some(bytes) = c.read_at(&path, Some(common), Tool::Git, &file) {
            if !is_lfs_only_hook(&bytes) { c.add(Tool::Git, &file, format!("hook: {name}"), &bytes); }
        }
    }
}

fn resolve_git(c: &mut Ctx<'_>, rel: &str) -> Option<(PathBuf, PathBuf)> {
    let real = c.enter(&c.dir.join(".git"), None, Tool::Git, rel)?;
    if real.is_dir() { return Some((real.clone(), real)); }
    let bytes = c.bytes(&real, Tool::Git, rel)?;
    let gitdir = std::str::from_utf8(&bytes).ok().and_then(|t| t.lines().next())
        .and_then(|l| l.trim().strip_prefix("gitdir:"))
        .and_then(|r| real.parent().map(|p| canonical(&p.join(r.trim())))).filter(|p| p.is_dir());
    let Some(gitdir) = gitdir else { c.add(Tool::Git, rel, "cannot be read", &bytes); return None; };
    let common = read_bounded(&gitdir.join("commondir")).ok().and_then(|b| String::from_utf8(b).ok())
        .map(|s| canonical(&gitdir.join(s.trim()))).filter(|p| p.is_dir());
    Some((gitdir.clone(), common.unwrap_or(gitdir)))
}

/// Whether the repository itself brings this file, so that a pull can change it.
pub(crate) fn tracks(file: &Path) -> bool {
    let Some(root) = file.ancestors().skip(1).find(|up| up.join(".git").exists()) else { return false };
    let link = root.join(".git");
    let own = match read_bounded(&link).ok().filter(|_| link.is_file()).and_then(|bytes| String::from_utf8(bytes).ok()) {
        Some(text) => text.trim().strip_prefix("gitdir:").map_or(link, |place| root.join(place.trim())),
        None => link,
    };
    let Ok(index) = std::fs::read(own.join("index")) else { return false };
    let name = format!("{}\0", file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('\\', "/"));
    // A part of the list can stand in a file of its own.
    let split = || std::fs::read_dir(&own).into_iter().flatten().flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("sharedindex."));
    // The fourth form of this list shortens the names, so there it cannot be told.
    index.get(4..8) == Some(&[0, 0, 0, 4][..]) || index.windows(name.len()).any(|part| part == name.as_bytes()) || split()
}

fn parse_git_config(bytes: &[u8], file: &str, dir: &Path, c: &mut Ctx<'_>) {
    let Ok(text) = std::str::from_utf8(bytes) else { c.add(Tool::Git, file, "cannot be read", bytes); return; };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (mut sec, mut sub, lines, mut i) = (String::new(), None::<String>, text.lines().collect::<Vec<_>>(), 0);
    while i < lines.len() {
        let mut line = lines[i].trim_start();
        if line.is_empty() || line.starts_with(['#', ';']) { i += 1; continue; }
        if line.starts_with('[') {
            let Some((s, b, rest)) = parse_section(line) else { c.add_part(Tool::Git, file, "cannot be read", bytes); return; };
            (sec, sub, line) = (s, b, rest.trim_start());
            if line.is_empty() || line.starts_with(['#', ';']) { i += 1; continue; }
        }
        let mut joined = String::from(line);
        while joined.chars().rev().take_while(|&ch| ch == '\\').count() % 2 == 1 {
            joined.pop();
            i += 1;
            if i < lines.len() { joined.push_str(lines[i]); } else { break; }
        }
        i += 1;
        if let Some((k, v)) = parse_kv(&joined) { check_git_kv((&sec, sub.as_deref()), &k, &v, file, dir, c); }
    }
}

fn parse_section(line: &str) -> Option<(String, Option<String>, &str)> {
    let (mut in_q, mut esc, mut end) = (false, false, None);
    for (idx, ch) in line[1..].char_indices() {
        if esc { esc = false; } else if ch == '\\' && in_q { esc = true; }
        else if ch == '"' { in_q = !in_q; } else if ch == ']' && !in_q { end = Some(idx); break; }
    }
    let end = end?;
    let (hdr, rest) = (line[1..1 + end].trim(), &line[2 + end..]);
    if let Some((s, q)) = hdr.split_once('"') {
        let (mut out, mut e) = (String::new(), false);
        for ch in q.strip_suffix('"')?.chars() { if e { out.push(ch); e = false; } else if ch == '\\' { e = true; } else { out.push(ch); } }
        Some((s.trim().to_ascii_lowercase(), Some(out), rest))
    } else if let Some((s, b)) = hdr.split_once('.') {
        Some((s.trim().to_ascii_lowercase(), Some(b.trim().to_ascii_lowercase()), rest))
    } else { Some((hdr.to_ascii_lowercase(), None, rest)) }
}

fn parse_kv(line: &str) -> Option<(String, String)> {
    let (k, rv) = line.split_once('=')?;
    let key = k.trim().to_ascii_lowercase();
    if key.is_empty() { return None; }
    let (mut out, mut in_q, mut esc) = (String::new(), false, false);
    for ch in rv.trim_start().chars() {
        if esc { out.push(match ch { 'n' => '\n', 't' => '\t', 'b' => '\x08', o => o }); esc = false; }
        else if ch == '\\' { esc = true; } else if ch == '"' { in_q = !in_q; }
        else if !in_q && matches!(ch, '#' | ';') { break; } else { out.push(ch); }
    }
    Some((key, out.trim_end().into()))
}

fn check_git_kv((sec, sub): (&str, Option<&str>), key: &str, val: &str, file: &str, dir: &Path, c: &mut Ctx<'_>) {
    if val.is_empty() { return; }
    let counts = match (sec, sub, key) {
        ("core", None, "fsmonitor") => !matches!(val.to_ascii_lowercase().as_str(), "true" | "false"),
        ("core", None, "hookspath" | "sshcommand" | "pager" | "editor" | "askpass") | ("diff", None, "external") => true,
        ("diff", Some(_), "command" | "textconv") | ("merge", Some(_), "driver") => true,
        ("filter", Some(_), "clean" | "smudge" | "process") => !matches!(
            (key, val.split_whitespace().collect::<Vec<_>>().join(" ").as_str()),
            ("clean", "git-lfs clean -- %f") | ("smudge", "git-lfs smudge -- %f") | ("process", "git-lfs filter-process")
        ),
        ("credential", _, "helper") | ("include", None, "path") | ("includeif", _, "path") => true,
        ("alias", _, _) | ("submodule", Some(_), "update") => val.trim_start().starts_with('!'),
        ("trailer", Some(_), "command" | "cmd") => true,
        ("gpg", _, "program" | "defaultkeycommand") | ("interactive", None, "difffilter") | ("sequence", None, "editor") => true,
        // `pager.log = false` starts nothing.
        ("pager", None, _) => !matches!(val.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "0" | "1"),
        ("difftool" | "mergetool" | "browser" | "man" | "guitool" | "tar", Some(_), "cmd" | "path" | "command") | ("uploadpack", None, "packobjectshook") => true,
        ("remote", Some(_), "uploadpack" | "receivepack" | "vcs") => !matches!(val, "git-upload-pack" | "git-receive-pack"),
        ("remote", Some(_), "url" | "pushurl") | ("submodule", Some(_), "url") => val.trim_start().starts_with("ext::"),
        ("url", Some(base), "insteadof" | "pushinsteadof") => base.starts_with("ext::"),
        _ => false,
    };
    if !counts { return; }
    let says = format!("git {}: {val}", sub.map_or_else(|| format!("{sec}.{key}"), |s| format!("{sec}.{s}.{key}")));
    c.add_part(Tool::Git, file, &says, says.as_bytes());
    // Another settings file is named from the folder of this one.
    c.programs(Tool::Git, val, Some(dir));
    if key == "hookspath" {
        let hooks = canonical(&c.root.join(val));
        if hooks.starts_with(c.boundary) { c.files_in(Tool::Git, &hooks); }
        // Husky keeps the hooks that it starts one folder higher.
        if hooks.ends_with("_") { hooks.parent().filter(|up| up.starts_with(c.boundary)).into_iter().for_each(|up| c.files_in(Tool::Git, up)); }
    }
}

fn is_lfs_only_hook(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else { return false };
    let safe_guard = |s: &str| s.split(';').map(str::trim).filter(|p| !p.is_empty()).all(|p| {
        !p.contains(['|', '&', '`']) && !p.contains("$(") && (p.starts_with("printf ") || p.starts_with("echo ") || p.starts_with("exit "))
    });
    let (mut saw_lfs, mut guard) = (false, false);
    let text = text.replace("2>&1", "").replace(">&2", "");
    for (idx, line) in text.lines().map(str::trim).enumerate() {
        if idx == 0 && line.starts_with("#!") {
            if !matches!(line, "#!/bin/sh" | "#!/usr/bin/env sh" | "#!/bin/bash" | "#!/usr/bin/env bash") { return false; }
            continue;
        }
        if line.is_empty() || line.starts_with('#') { continue; }
        if line.contains('`') || line.contains("$(") { return false; }
        if let Some((h, t)) = line.split_once("|| {") {
            let (h, t) = (h.trim(), t.trim());
            if !h.starts_with("command -v git-lfs") || h.contains([';', '|', '&']) || !safe_guard(t.strip_suffix('}').unwrap_or(t)) { return false; }
            guard = !t.ends_with('}');
        } else if guard {
            if line == "}" { guard = false; } else if !safe_guard(line) { return false; }
        } else {
            let cmd = line.strip_prefix("exec ").unwrap_or(line).trim_start();
            if !(cmd.starts_with("git lfs ") || cmd.starts_with("git-lfs ")) || cmd.contains([';', '&', '|', '>', '<']) { return false; }
            saw_lfs = true;
        }
    }
    saw_lfs && !guard
}

/// The folder that this one is a Git work copy of. Both sides have to say so, because a `.git` file
/// alone could name any folder.
pub(crate) fn main_folder(folder: &Path) -> Option<PathBuf> {
    let link = canonical(folder).join(".git");
    if !link.is_file() { return None; }
    let read = |path: &Path| read_bounded(path).ok().and_then(|bytes| String::from_utf8(bytes).ok());
    let place = canonical(&link.parent()?.join(read(&link)?.lines().next()?.trim().strip_prefix("gitdir:")?.trim()));
    let back = PathBuf::from(read(&place.join("gitdir"))?.trim());
    let copies = place.parent()?;
    let git = copies.parent()?;
    let genuine = canonical(&back) == canonical(&link) && copies.file_name()? == "worktrees" && git.file_name()? == ".git";
    genuine.then(|| git.parent().map(Path::to_path_buf)).flatten()
}
