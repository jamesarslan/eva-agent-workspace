//! Packages that a command would fetch from the internet, next to what the project already names.
use super::{operands, own, Ctx, Place, Word};
use std::path::Path;

/// Files in which a project says what it uses (for runners such as `npx` and `uvx`).
const JS: &[&str] = &["package.json", "package-lock.json", "pnpm-lock.yaml", "yarn.lock", "bun.lock"];
const PYTHON: &[&str] = &["uv.lock", "pyproject.toml", "poetry.lock", "Pipfile", "Pipfile.lock", "requirements.txt", "requirements-dev.txt"];
const MOST_BYTES: u64 = 16 * 1024 * 1024;
const REMOTE: &[&str] = &[
    "--git", "--registry", "-i", "--index-url", "--extra-index-url", "--index", "--default-index", "--config",
    "--config-setting", "--config-settings", "--proxy", "--https-proxy", "--trusted-host", "--source", "--pypi-mirror",
    "--raw-sources",
];
const PATHS: &[&str] = &[
    "--prefix", "--root", "--target-dir", "--path", "--manifest-path", "--dir", "-C", "--cwd", "--directory", "--project",
    "--userconfig", "--globalconfig", "--global-dir", "--global-folder", "--modules-folder", "--config-file", "--cache-dir",
    "--requirement", "--requirements", "--editable", "--constraint", "--constraints", "--build-constraint", "--find-links",
    "--with-requirements", "--with-editable", "--script", "--dest", "--src", "--log", "--cert", "--client-cert",
    "--overrides", "-modfile",
];
const PY_PATHS: &[&str] = &["-r", "-e", "-c", "-t", "--target", "-f"];
const VALUES: &[&str] = &[
    "--python", "-p", "--group", "--extra", "-F", "--features", "--filter", "-w", "--workspace", "--location", "--rev", "--branch",
    "--tag", "--package", "--rename", "--target", "-mod", "--from", "--with", "--color", "--python-preference", "--python-fetch",
    "--allow-insecure-host", "--link-mode", "--index-strategy", "--keyring-provider", "--exclude-newer", "--resolution",
    "--prerelease", "--fork-strategy", "--env-file", "--retries", "--timeout", "--exists-action", "-Z",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Family { Js, Python, Rust, Go }

fn is_path(text: &str) -> bool {
    text.starts_with(['.', '/', '\\', '~']) || own::has_drive(text)
        || [".whl", ".tar.gz", ".tgz", ".zip"].iter().any(|ext| text.ends_with(ext))
}

fn looks_like_path(text: &str) -> bool {
    is_path(text) || text.contains(['/', '\\'])
}

fn strip_py_extras(text: &str) -> &str {
    text.strip_suffix(']').and_then(|s| s.rsplit_once('[')).map_or(text, |(base, _)| base)
}

/// Whether `val` resolves inside the project, rejecting symlinks (including dangling ones) that
/// point outside the project.
pub(super) fn inside_project(val: &str, dynamic: bool, ctx: &Ctx) -> bool {
    let Place::Inside(path) = ctx.place_text(val, dynamic) else { return false };
    let Some(project) = ctx.project.as_deref() else { return false };
    if let Some(real) = ctx.resolved(&path) {
        if !ctx.holds(&real) {
            return false;
        }
    }
    let escapes = |p: &Path| {
        p.ancestors().take_while(|a| a.starts_with(project) && *a != project).any(|a| {
            a.read_link().ok().is_some_and(|target| {
                let abs = if target.is_absolute() { target } else { a.parent().unwrap_or(project).join(target) };
                ctx.relative(&super::normalize(&abs)).is_none()
            })
        })
    };
    if escapes(&path) || ctx.absolute(val).is_some_and(|raw| escapes(&raw)) {
        return false;
    }
    true
}

/// Whether a specifier is dynamic, directly remote (URL/git/VCS), or outside the project.
fn is_untrusted(family: Family, word: &Word, ctx: &Ctx) -> bool {
    let text = word.text.trim();
    if word.dynamic || text.contains("://") || text.starts_with("git+") {
        return true;
    }
    if family == Family::Js {
        if let Some((_, rest)) = ["file:", "link:", "portal:"].iter().find_map(|p| text.split_once(p)) {
            return !inside_project(rest, false, ctx);
        }
        if ["github:", "gitlab:", "bitbucket:", "gist:", "git:"].iter().any(|p| text.contains(p)) {
            return true;
        }
        if text.starts_with('@') && text.matches('/').count() > 1 {
            return true;
        }
    }
    if family == Family::Python {
        if text.contains(" @ ") || text.contains("file:") {
            return true;
        }
    }
    if is_path(text) {
        let check = if family == Family::Python { strip_py_extras(text) } else { text };
        return !inside_project(check, word.dynamic, ctx);
    }
    family == Family::Js && !text.starts_with('@') && text.contains('/')
}

/// Whether this package would come from the internet and the project does not know it yet.
pub(super) fn is_new(family: Family, word: &Word, ctx: &Ctx) -> bool {
    is_untrusted(family, word, ctx) || !known(family, bare_name(word.text.trim()), ctx)
}

fn bare_name(text: &str) -> &str {
    let from = usize::from(text.starts_with('@'));
    &text[..text[from..].find(['@', '=', '<', '>', '~', '!', '[', ';', ' ']).map_or(text.len(), |at| from + at)]
}

fn known(family: Family, name: &str, ctx: &Ctx) -> bool {
    let (Some(project), false) = (&ctx.project, name.is_empty()) else { return false };
    let here = ctx.cwd.as_deref().filter(|cwd| cwd.starts_with(project)).unwrap_or(project);
    let (files, name) = match family {
        Family::Js => (JS, name.to_string()),
        Family::Python => (PYTHON, name.to_ascii_lowercase().replace('_', "-")),
        Family::Rust | Family::Go => return false,
    };
    here.ancestors().take_while(|folder| folder.starts_with(project)).any(|folder| {
        family == Family::Js && folder.join("node_modules/.bin").join(&name).exists()
            || files.iter().any(|file| names_package(&folder.join(file), family, &name))
    })
}

fn names_package(file: &Path, family: Family, name: &str) -> bool {
    if !file.metadata().is_ok_and(|m| m.is_file() && m.len() <= MOST_BYTES) { return false; }
    let Ok(text) = std::fs::read_to_string(file) else { return false };
    text.lines().filter(|line| !line.trim_start().starts_with(['#', '/'])).any(|line| {
        let line = if family == Family::Python { line.to_ascii_lowercase().replace('_', "-") } else { line.to_string() };
        let part = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
        line.match_indices(name).any(|(at, _)| {
            !line[..at].chars().next_back().is_some_and(|c| part(c) || c == '@')
                && !line[at + name.len()..].chars().next().is_some_and(|c| part(c) || c == '/')
        })
    })
}

/// Whether Python install flags target the user home or system environment instead of the project.
pub(super) fn installs_globally(args: &[&Word]) -> bool {
    args.iter().any(|w| matches!(w.text.as_str(), "--user" | "--system" | "--break-system-packages" | "--global"))
}

/// Whether `program` is invoked via a virtualenv `bin/` or `Scripts/` path inside the project.
pub(super) fn is_local_venv_bin(program: &Word, ctx: &Ctx) -> bool {
    if program.dynamic || !program.text.contains(['/', '\\']) || !inside_project(&program.text, false, ctx) {
        return false;
    }
    Path::new(&program.text.replace('\\', "/"))
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|dir| dir.eq_ignore_ascii_case("bin") || dir.eq_ignore_ascii_case("scripts"))
}

/// Whether `word` is a project-local virtualenv activation script (`<venv>/bin/activate` or `Scripts/activate`).
pub(super) fn is_local_venv_activate(word: &Word, ctx: &Ctx) -> bool {
    if word.dynamic || !inside_project(&word.text, false, ctx) {
        return false;
    }
    let norm = word.text.replace('\\', "/");
    let mut parts = norm.rsplit('/');
    let file = parts.next().unwrap_or("");
    let parent = parts.next().unwrap_or("");
    file.eq_ignore_ascii_case("activate") && (parent.eq_ignore_ascii_case("bin") || parent.eq_ignore_ascii_case("scripts"))
}

/// Whether `args` explicitly specify a project-local Python target (`--target`, `-t`, `--prefix`)
/// or a project-local virtualenv `--python`/`-p` path.
pub(super) fn has_local_python_target(args: &[&Word], ctx: &Ctx) -> bool {
    let local_dir = |val: &str, dyn_flag: bool| inside_project(val, dyn_flag, ctx);
    let local_py = |val: &str, dyn_flag: bool| !dyn_flag && looks_like_path(val) && inside_project(val, false, ctx);
    let mut i = 0;
    while let Some(w) = args.get(i) {
        let t = w.text.as_str();
        if w.is("--") {
            break;
        } else if let Some((f, val)) = t.split_once('=').filter(|(f, _)| f.starts_with('-')) {
            if matches!(f, "--target" | "-t" | "--prefix") && local_dir(val, w.dynamic)
                || matches!(f, "--python" | "-p") && local_py(val, w.dynamic)
            {
                return true;
            }
            i += 1;
        } else if matches!(t, "--target" | "-t" | "--prefix") {
            if args.get(i + 1).is_some_and(|val| local_dir(&val.text, val.dynamic)) {
                return true;
            }
            i += 2;
        } else if matches!(t, "--python" | "-p") {
            if args.get(i + 1).is_some_and(|val| local_py(&val.text, val.dynamic)) {
                return true;
            }
            i += 2;
        } else if let Some(val) = (!t.starts_with("--")).then(|| t.strip_prefix("-t")).flatten().filter(|v| !v.is_empty()) {
            if local_dir(val, w.dynamic) {
                return true;
            }
            i += 1;
        } else if let Some(val) = (!t.starts_with("--")).then(|| t.strip_prefix("-p")).flatten().filter(|v| !v.is_empty()) {
            if local_py(val, w.dynamic) {
                return true;
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    false
}

#[derive(Default)]
pub(super) struct EnvFlags {
    pub(super) global: bool,
    pub(super) untrusted: bool,
    pub(super) local_venv: bool,
}

/// Inspect leading `KEY=VALUE` assignments (and `env KEY=VALUE`) in `words` for package-manager
/// overrides without reading the host environment.
pub(super) fn command_env(family: Family, words: &[Word], ctx: &Ctx) -> EnvFlags {
    let mut out = EnvFlags::default();
    let truthy = |v: &str| !v.is_empty() && !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off");
    let mut i = 0;
    while let Some(w) = words.get(i) {
        if let Some((k, v)) = w.text.split_once('=').filter(|(k, _)| {
            !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }) {
            let up = k.to_ascii_uppercase();
            match family {
                Family::Js => match up.as_str() {
                    "NPM_CONFIG_GLOBAL" | "PNPM_GLOBAL" if w.dynamic || truthy(v) => out.global = true,
                    "NPM_CONFIG_LOCATION" if w.dynamic || v.eq_ignore_ascii_case("global") => out.global = true,
                    "NPM_CONFIG_REGISTRY" | "YARN_REGISTRY" | "BUN_CONFIG_REGISTRY" => out.untrusted = true,
                    "NPM_CONFIG_PREFIX" | "NPM_CONFIG_USERCONFIG" | "NPM_CONFIG_GLOBALCONFIG" | "PNPM_HOME" => {
                        if !inside_project(v, w.dynamic, ctx) {
                            out.untrusted = true;
                        }
                    }
                    _ => {}
                },
                Family::Python => match up.as_str() {
                    "PIP_USER" | "PIP_BREAK_SYSTEM_PACKAGES" | "UV_SYSTEM_PYTHON" | "UV_BREAK_SYSTEM_PACKAGES"
                        if w.dynamic || truthy(v) =>
                    {
                        out.global = true;
                    }
                    "PIP_INDEX_URL" | "PIP_EXTRA_INDEX_URL" | "UV_INDEX_URL" | "UV_EXTRA_INDEX_URL"
                    | "UV_DEFAULT_INDEX" | "UV_INDEX" => out.untrusted = true,
                    "PIP_FIND_LINKS" | "UV_FIND_LINKS" | "PIP_TARGET" | "PIP_PREFIX" | "PIP_ROOT"
                    | "PIP_CONFIG_FILE" | "UV_CONFIG_FILE" | "UV_PROJECT" | "UV_CACHE_DIR" => {
                        if !inside_project(v, w.dynamic, ctx) {
                            out.untrusted = true;
                        }
                    }
                    "UV_PYTHON" => {
                        if w.dynamic || looks_like_path(v) && !inside_project(v, false, ctx) {
                            out.untrusted = true;
                        }
                    }
                    "VIRTUAL_ENV" => {
                        if inside_project(v, w.dynamic, ctx) {
                            out.local_venv = true;
                        } else {
                            out.untrusted = true;
                        }
                    }
                    _ => {}
                },
                Family::Rust => {
                    if up.starts_with("CARGO_REGISTRIES_") || up.starts_with("CARGO_SOURCE_") || up.starts_with("CARGO_NET_") {
                        out.untrusted = true;
                    } else if matches!(up.as_str(), "CARGO_HOME" | "CARGO_TARGET_DIR") && !inside_project(v, w.dynamic, ctx) {
                        out.untrusted = true;
                    }
                }
                Family::Go => match up.as_str() {
                    "GOPROXY" | "GONOSUMDB" | "GONOPROXY" => out.untrusted = true,
                    "GOPATH" | "GOMODCACHE" if !inside_project(v, w.dynamic, ctx) => out.untrusted = true,
                    _ => {}
                },
            }
            i += 1;
        } else if w.is("env") {
            i = super::skip_flags(words, i + 1, &["-u", "--unset", "-C", "--chdir"]);
        } else {
            break;
        }
    }
    out
}

/// Scans flags for custom sources or paths pointing outside the project. Returns `None` if any
/// flag is untrusted, or `Some(plain)` with the remaining non-consumed words.
fn filter_flags<'a>(family: Family, args: &[&'a Word], extra_paths: &[&str], ctx: &Ctx) -> Option<Vec<&'a Word>> {
    let is_path_flag = |f: &str| {
        PATHS.contains(&f)
            || extra_paths.contains(&f)
            || family == Family::Python && PY_PATHS.contains(&f)
    };
    let outside = |val: &str, dyn_flag: bool| {
        let check = if family == Family::Python { strip_py_extras(val) } else { val };
        !inside_project(check, dyn_flag, ctx)
    };
    let is_remote = |f: &str| {
        REMOTE.contains(&f)
            || family == Family::Js && (f.ends_with(":registry") || f == "-c")
    };
    let bad = |f: &str, val: &str, dyn_flag: bool| {
        is_remote(f)
            || is_path_flag(f) && outside(val, dyn_flag)
            || family == Family::Python && matches!(f, "--python" | "-p") && (dyn_flag || looks_like_path(val) && outside(val, dyn_flag))
    };
    let (mut plain, mut i) = (Vec::new(), 0);
    while let Some(w) = args.get(i) {
        let t = w.text.as_str();
        if w.is("--") {
            plain.extend_from_slice(&args[i..]);
            break;
        } else if let Some((f, val)) = t.split_once('=').filter(|(f, _)| f.starts_with('-')) {
            if bad(f, val, w.dynamic) { return None; }
            i += 1;
        } else if is_remote(t) {
            return None;
        } else if is_path_flag(t) || VALUES.contains(&t) {
            if args.get(i + 1).map_or(is_path_flag(t), |val| bad(t, &val.text, val.dynamic)) { return None; }
            i += 2;
        } else if let Some((f, val)) = (!t.starts_with("--") && t.starts_with('-')).then(|| t.get(..2).zip(t.get(2..))).flatten().filter(|(_, v)| !v.is_empty()) {
            if bad(f, val, w.dynamic) { return None; }
            i += 1;
        } else {
            plain.push(w);
            i += 1;
        }
    }
    Some(plain)
}

/// Whether runner flags (`npx`, `uvx`, `uv run`, etc.) specify a custom registry/index or outside path.
pub(super) fn has_untrusted_flags(family: Family, words: &[Word], ctx: &Ctx) -> bool {
    let refs: Vec<&Word> = words.iter().collect();
    filter_flags(family, &refs, &[], ctx).is_none()
}

/// Whether a local dependency `install` / `add` / `get` should ask:
/// - Always asks if any flag uses a custom source/registry or points outside the project (including symlinks).
/// - When `allow_new` is true (project-managed tool or identified project-local Python target), ordinary
///   registry packages stay allowed and only untrusted specifiers (URL/git/outside/dynamic) ask.
/// - When `allow_new` is false (bare `pip install`/`uv pip install`/`pip download`), falls back to
///   requiring packages to already be listed by the project.
pub(super) fn installs_new(
    family: Family,
    args: &[&Word],
    skip: usize,
    allow_new: bool,
    extra_paths: &[&str],
    ctx: &Ctx,
) -> bool {
    let Some(plain) = filter_flags(family, args, extra_paths, ctx) else {
        return true;
    };
    operands(&plain).iter().skip(skip).any(|w| {
        if allow_new { is_untrusted(family, w, ctx) } else { is_new(family, w, ctx) }
    })
}
