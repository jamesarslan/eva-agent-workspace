//! One request and one reply over SSH. No service, listening socket or
//! persistent connection to the multiplexer. The host chooses every program.
use super::{valid_folder, Action, Envelope, Result, CHECK, FOLDER, LOCKED, MAX, STALE, VERSION};
use crate::{
    directory::Directory,
    watch::{machine, selected, Host, Machine, Project},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

const UNAVAILABLE: &str =
    "Could not list sessions. Check that the SSH account can run ps and tmux.";
const PRESET:&str="Select a preset with a matching primary model. Check OMP on this computer and reload its presets.";
const START: &str = "Unable to confirm that OMP started. Refresh this folder before trying again.";
const TMUX: &str = "Install tmux on this computer and try again.";
const OMP: &str = "Install OMP with preset and approval support for this SSH user.";
const CHANGED: &str = "The terminal changed. Read the preview again before sending input.";

// Only a specific, existing directory below the signed-in user's home.
// A request for a parent must never reveal other, nested projects.
fn folder(home: &Path, raw: &str) -> Result<(Project, Directory)> {
    if !valid_folder(raw) {
        return Err(FOLDER);
    }
    let home = home.canonicalize().map_err(|_| FOLDER)?;
    let path = home.join(raw.strip_prefix("~/").unwrap_or(raw));
    if path == home
        || !path.starts_with(&home)
        || path.canonicalize().ok().as_ref() != Some(&path)
        || !path.strip_prefix(&home).is_ok_and(|rel| {
            !rel.as_os_str().is_empty()
                && rel.components().all(|c| {
                    matches!(c, std::path::Component::Normal(_))
                        && !c.as_os_str().to_string_lossy().starts_with('.')
                })
        })
    {
        return Err(FOLDER);
    }
    let reference = Directory::open(&path).ok_or(FOLDER)?;
    let id = format!("remote:{}", reference.key());
    Ok((
        Project {
            id,
            folder: path,
            children: vec![],
            exact_folder: true,
            sandbox: false,
            actor: String::new(),
        },
        reference,
    ))
}

fn program(home: &Path) -> Option<PathBuf> {
    [
        home.join(".local/bin/omp"),
        home.join(".bun/bin/omp"),
        PathBuf::from("/opt/homebrew/bin/omp"),
        PathBuf::from("/usr/local/bin/omp"),
        PathBuf::from("/usr/bin/omp"),
    ]
    .into_iter()
    .find(|f| {
        f.is_file()
            && f.to_str()
                .is_some_and(|s| !s.chars().any(|c| matches!(c, '#' | '$') || c.is_control()))
    })
}

fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn presets(bin: &Path) -> Result<Vec<Value>> {
    use eva_local::presets as omp;
    let cfg = omp::default_omp_config_path().ok_or(PRESET)?;
    let info = omp::probe_omp_capabilities(Some(bin), Some(&cfg));
    if !info.supports_approval_mode || !info.supports_preset {
        return Err(OMP);
    }
    let mut list = Vec::new();
    for p in &info.presets {
        if !super::name(&p.name)
            || info
                .presets
                .iter()
                .filter(|x| x.name.eq_ignore_ascii_case(&p.name))
                .count()
                != 1
        {
            continue;
        }
        let model = p.default_model.as_deref().filter(|s| {
            s.len() <= 256
                && !s.starts_with('-')
                && s.bytes().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, b'/' | b'-' | b':' | b'_' | b'.' | b'+' | b'@')
                })
        });
        let error = if model.is_some() {
            info.preset_model(p).err()
        } else {
            Some("Check the primary model in OMP.")
        };
        // Pin every role as well as the displayed primary. The host never
        // sends account, provider key or environment fields to the client.
        let stamp = digest(serde_json::to_vec(&p).map_err(|_| PRESET)?);
        list.push(json!({"name":p.name,"stamp":stamp,"model":model,"error":error}));
        if list.len() >= 256 {
            break;
        }
    }
    Ok(list)
}

fn launch_args<'a>(
    session: &'a str,
    folder: &'a str,
    bin: &'a str,
    preset: &'a str,
    model: &'a str,
) -> Vec<&'a str> {
    // Multiple arguments mean exec, not the tmux single-string shell form.
    vec![
        "new-session",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-s",
        session,
        "-c",
        folder,
        bin,
        "--preset",
        preset,
        "--model",
        model,
        "--approval-mode",
        "always-ask",
    ]
}
async fn find(p: &Project, id: &str) -> Result<machine::Target> {
    let target = selected(&Host, p, id).await.map_err(|_| STALE)?;
    if target.cwd != p.folder {
        return Err(STALE);
    }
    Ok(target)
}

// A fresh OMP profile shows a full-screen startup or setup wizard. Enter
// there can pick an option, rather than submit the prompt the owner sees.
fn setup_pending(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    t.contains("ctrl+c exit setup")
        || t.contains("press ⏎ to skip")
        || t.contains("esc skip") && t.contains("enter confirm")
}

async fn process(home: &Path, req: Envelope) -> Result<Value> {
    if req.version != VERSION || !machine::OUTSIDE_SUPPORTED {
        return Err(CHECK);
    }
    req.action.validate()?;
    let (p, bound) = folder(home, &req.folder)?;
    let dir = p.folder.to_str().ok_or(FOLDER)?;
    if req.action.key().is_some_and(|key| key != bound.key()) {
        return Err(STALE);
    }
    let tool = machine::tmux();
    let bin = program(home);
    match req.action {
        Action::List => {
            let mut snapshot = Host.discover(&p, true).await.map_err(|_| UNAVAILABLE)?;
            snapshot.sessions.retain(|t| t.cwd == p.folder);
            snapshot.sessions.sort_by_key(|t| t.pid);
            snapshot.sessions.truncate(128);
            if !bound.matches(&p.folder) {
                return Err(STALE);
            }
            Ok(
                json!({"key":bound.key(),"folder":dir,"platform":std::env::consts::OS,
               "tmux":tool.is_some(),"omp":bin.is_some(),"server":snapshot.tmux,
               "partial":snapshot.outside_unavailable,"sessions":snapshot.sessions}),
            )
        }
        Action::Presets { .. } => Ok(json!({"presets":presets(&bin.ok_or(OMP)?)?})),
        Action::Start {
            preset,
            stamp,
            ticket,
            ..
        } => {
            let tmux = tool.ok_or(TMUX)?;
            let exe = bin.ok_or(OMP)?;
            let choices = presets(&exe)?;
            let primary = choices
                .iter()
                .find(|v| v["name"] == preset && v["stamp"] == stamp && v["error"].is_null())
                .and_then(|v| v["model"].as_str())
                .ok_or(PRESET)?;
            if !bound.matches(&p.folder) || !valid_folder(dir) {
                return Err(STALE);
            }
            let session = format!("eva-{ticket}");
            let args = launch_args(&session, dir, exe.to_str().ok_or(OMP)?, &preset, primary);
            let out = machine::command(tmux, &args, None, 64)
                .await
                .map_err(|_| START)?;
            let pane = std::str::from_utf8(&out).map_err(|_| START)?.trim();
            if !pane
                .strip_prefix('%')
                .is_some_and(|id| id.parse::<u32>().is_ok())
            {
                return Err(START);
            }
            Ok(json!({"pane":pane,"session":session}))
        }
        Action::Preview { id, .. } => {
            let target = find(&p, &id).await?;
            let text = Host.preview(&target).await.map_err(|_| STALE)?;
            let current = find(&p, &id).await?;
            if !bound.matches(&p.folder) {
                return Err(STALE);
            }
            let setup = setup_pending(&text);
            Ok(
                json!({"text":text,"stamp":digest(&text),"can_control":current.can_control && !setup,"setup":setup}),
            )
        }
        action => {
            let (id, stamp, text) = match &action {
                Action::Send {
                    id, stamp, text, ..
                } => (id, stamp, Some(text.as_str())),
                Action::Interrupt { id, stamp, .. } => (id, stamp, None),
                _ => return Err(CHECK),
            };
            let target = find(&p, id).await?;
            if !target.can_control {
                return Err(LOCKED);
            }
            let preview = Host.preview(&target).await.map_err(|_| STALE)?;
            if setup_pending(&preview) {
                return Err("Complete setup in the original terminal before sending input.");
            }
            if digest(&preview) != *stamp {
                return Err(CHANGED);
            }
            let current = find(&p, id).await?;
            if !current.can_control || !bound.matches(&p.folder) {
                return Err(STALE);
            }
            Host.input(&current, text).await.map_err(|_| CHANGED)?;
            Ok(json!({"ok":true}))
        }
    }
}

#[tokio::main(flavor = "current_thread")]
pub(crate) async fn serve() {
    let mut buf = Vec::new();
    let input = std::io::stdin().take(16385).read_to_end(&mut buf);
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    if !matches!(input, Ok(1..=16384)) {
        return;
    }
    let Ok(req) = serde_json::from_slice::<Envelope>(&buf) else {
        return;
    };
    let data = process(Path::new(&home), req)
        .await
        .unwrap_or_else(|e| json!({"error":e}));
    let out = json!({"version":VERSION,"data":data}).to_string();
    if out.len() < MAX as usize {
        println!("{out}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_is_always_a_dedicated_process_with_vendor_prompts() {
        let args = launch_args(
            "eva-example",
            "/home/demo/Project A",
            "/usr/bin/omp",
            "example",
            "demo/sky",
        );
        assert!(args.ends_with(&[
            "-c",
            "/home/demo/Project A",
            "/usr/bin/omp",
            "--preset",
            "example",
            "--model",
            "demo/sky",
            "--approval-mode",
            "always-ask"
        ]));
        assert!(setup_pending(
            "Up/Down select · Enter confirm · Esc skip · Ctrl+C exit setup"
        ));
        assert!(!setup_pending("Ready. Type your question."));
    }
    #[cfg(unix)]
    #[test]
    fn must_choose_exact_child_without_symlink_or_parent() {
        use std::{fs, os::unix::fs::symlink};
        let t = tempfile::Builder::new()
            .prefix("watch-test-")
            .tempdir()
            .unwrap();
        let base = t.path().canonicalize().unwrap();
        let root = base.join("workspace");
        let p = root.join("example");
        fs::create_dir_all(&p).unwrap();
        fs::create_dir_all(root.join(".private")).unwrap();
        symlink(&p, root.join("renamed")).unwrap();
        for raw in ["~/example", "example", p.to_str().unwrap()] {
            let (project, _) = folder(&root, raw).unwrap();
            assert_eq!(project.folder, p);
            assert!(project.owns(&p));
            assert!(!project.owns(&p.join("src")));
        }
        for raw in [
            "~",
            "~/",
            "renamed",
            "../workspace",
            ".private",
            base.to_str().unwrap(),
            root.to_str().unwrap(),
        ] {
            assert!(folder(&root, raw).is_err());
        }
    }
}
