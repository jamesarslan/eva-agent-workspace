use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::running::Program;
use crate::types::{StoreKind, StoreLocation};

/// Canonical list of all readable agent tools in order.
pub const READABLE_HARNESSES: &[&str] = &["OMP", "Pi", "Claude Code", "Codex", "opencode", "Hermes"];

/// Environment and home-directory abstraction so callers and tests can inject isolated paths.
pub trait Env {
    fn home_dir(&self) -> Option<PathBuf>;
    fn data_dir(&self) -> Option<PathBuf>;
    fn var(&self, name: &str) -> Option<String>;
    fn is_windows(&self) -> bool {
        cfg!(windows)
    }
    /// The programs of this user that run now, as far as the system tells.
    fn programs(&self) -> Vec<Program> {
        Vec::new()
    }
}

/// Production environment backed by process environment variables.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsEnv;

impl Env for OsEnv {
    fn home_dir(&self) -> Option<PathBuf> {
        #[cfg(windows)]
        {
            env::var_os("USERPROFILE")
                .or_else(|| env::var_os("HOME"))
                .map(PathBuf::from)
        }
        #[cfg(not(windows))]
        {
            env::var_os("HOME")
                .or_else(|| env::var_os("USERPROFILE"))
                .map(PathBuf::from)
        }
    }

    fn data_dir(&self) -> Option<PathBuf> {
        if let Some(dir) = env::var_os("EVA_HOME").or_else(|| env::var_os("WORKBENCH_DATA")) {
            return Some(PathBuf::from(dir));
        }
        self.home_dir().map(|h| h.join(".local").join("share").join("eva"))
    }

    fn var(&self, name: &str) -> Option<String> {
        env::var(name).ok()
    }

    fn programs(&self) -> Vec<Program> {
        crate::running::programs()
    }
}

fn make_absolute(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else {
        env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    }
}

/// Resolves the user's own harness home, ignoring any path relocated inside `<data_dir>/clients`.
pub fn account_home(env: &dyn Env, var: &str, default_rel: &str) -> PathBuf {
    let home = env.home_dir().unwrap_or_default();
    let clients = env.data_dir().map(|d| d.join("clients"));
    if let Some(raw) = env.var(var) {
        if !raw.is_empty() {
            let candidate = make_absolute(PathBuf::from(raw));
            let relocated = clients
                .as_deref()
                .map(|c| candidate.starts_with(c))
                .unwrap_or(false);
            if !relocated {
                return candidate;
            }
        }
    }
    default_rel
        .split('/')
        .filter(|seg| !seg.is_empty())
        .fold(home, |acc, seg| acc.join(seg))
}

fn sorted_subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// Returns the history store locations for a given agent tool.
pub fn stores(env: &dyn Env, harness: &str) -> Vec<StoreLocation> {
    let home = env.home_dir().unwrap_or_default();
    let slots = env
        .data_dir()
        .map(|d| sorted_subdirs(&d.join("clients")))
        .unwrap_or_default();

    match harness {
        "OMP" => {
            let mut rows = vec![(home.join(".omp").join("agent"), StoreKind::Account)];
            for profile in sorted_subdirs(&home.join(".omp").join("profiles")) {
                let name = profile
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("");
                if name.starts_with("workbench-") || name.starts_with("local-agent-workbench") {
                    rows.push((profile.join("agent"), StoreKind::Workbench));
                }
            }
            rows.into_iter()
                .map(|(h, store)| StoreLocation {
                    root: h.join("sessions"),
                    home: h,
                    store,
                })
                .collect()
        }
        "Pi" => {
            let account = account_home(env, "PI_CODING_AGENT_DIR", ".pi/agent");
            let mut rows = vec![(account, StoreKind::Account)];
            for slot in slots {
                rows.push((slot.join("pi"), StoreKind::Workbench));
            }
            rows.into_iter()
                .map(|(h, store)| StoreLocation {
                    root: h.join("sessions"),
                    home: h,
                    store,
                })
                .collect()
        }
        "Claude Code" | "Codex" => {
            let (var, default_rel, part, leaf) = if harness == "Claude Code" {
                ("CLAUDE_CONFIG_DIR", ".claude", "claude", "projects")
            } else {
                ("CODEX_HOME", ".codex", "codex", "sessions")
            };
            let account = account_home(env, var, default_rel);
            let mut rows = vec![(account, StoreKind::Account)];
            for slot in slots {
                rows.push((slot.join(part), StoreKind::Workbench));
            }
            rows.into_iter()
                .map(|(h, store)| StoreLocation {
                    root: h.join(leaf),
                    home: h,
                    store,
                })
                .collect()
        }
        "opencode" => {
            let base = env
                .var("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(|v| make_absolute(PathBuf::from(v)))
                .unwrap_or_else(|| make_absolute(home.join(".local/share")));
            let oc_home = base.join("opencode");
            vec![StoreLocation {
                root: oc_home.join("opencode.db"),
                home: oc_home,
                store: StoreKind::Account,
            }]
        }
        "Hermes" => {
            let own = match env.var("LOCALAPPDATA").filter(|v| env.is_windows() && !v.is_empty()) {
                Some(local) => PathBuf::from(local).join("hermes"),
                None => home.join(".hermes"),
            };
            let main = env.var("HERMES_HOME").filter(|v| !v.is_empty()).map_or(own, |v| make_absolute(v.into()));
            let mut homes = sorted_subdirs(&main.join("profiles"));
            homes.insert(0, main);
            homes
                .into_iter()
                .map(|home| StoreLocation { root: home.join("state.db"), home, store: StoreKind::Account })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Returns the readable agent tools in canonical order.
pub fn harnesses() -> Vec<&'static str> {
    READABLE_HARNESSES.to_vec()
}

/// Filters a caller-provided harness list down to the ones with history readers.
pub fn harnesses_from<'a>(known: &[&'a str]) -> Vec<&'a str> {
    known
        .iter()
        .copied()
        .filter(|h| READABLE_HARNESSES.contains(h))
        .collect()
}
