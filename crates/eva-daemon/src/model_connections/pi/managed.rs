//! Windows installations from pi.dev use a command file and a versioned Node
//! package. Read the installer metadata, never run the command file or shell.
use crate::route::BinEnv;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const PACKAGE: &str = "@earendil-works/pi-coding-agent";
const ENTRY: &str = "dist/bundle/cli.js";
pub(super) const MISSING: &str =
    "Use the official Pi installer with Node.js or a standalone pi.exe on Windows.";

pub(super) struct Install {
    pub(super) entry: PathBuf,
    node: PathBuf,
}

fn read(root: &Path, path: &Path, limit: u64) -> Option<String> {
    let path = path.canonicalize().ok()?;
    if !path.starts_with(root) || !path.is_file() {
        return None;
    }
    let mut s = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut s)
        .ok()?;
    (s.len() <= limit as usize).then_some(s)
}

pub(super) fn resolve(env: &BinEnv, shim: &Path, local: Option<&Path>) -> Option<Install> {
    let home = env.home.as_deref().filter(|p| p.is_absolute())?;
    let agent = home.join(".pi/agent");
    if shim != agent.join("bin/pi.cmd") || !shim.is_file() {
        return None;
    }
    let install = agent.join("install");
    let root = install.canonicalize().ok()?;
    if !root.starts_with(home.canonicalize().ok()?) {
        return None;
    }
    let marker: Value =
        serde_json::from_str(&read(&root, &root.join("managed-install.json"), 8192)?).ok()?;
    if marker["kind"] != "pi-managed-install"
        || marker["schemaVersion"] != 1
        || marker["layout"] != "releases-v1"
        || marker["entrypoint"]["type"] != "script"
        || Path::new(marker["entrypoint"]["path"].as_str()?) != shim
    {
        return None;
    }
    let current = read(&root, &root.join("current-version"), 128)?;
    let version = current.trim();
    if !version.starts_with(|c: char| c.is_ascii_digit())
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+_".contains(&c))
    {
        return None;
    }
    let package = install
        .join("releases")
        .join(version)
        .join("node_modules")
        .join(PACKAGE);
    let meta: Value =
        serde_json::from_str(&read(&root, &package.join("package.json"), 131072)?).ok()?;
    if meta["name"] != PACKAGE || meta["version"] != version || meta["bin"]["pi"] != ENTRY {
        return None;
    }
    // Check the canonical target, but pass the normal absolute path to Node.
    // Its module loader can fail to resolve a verbatim Windows drive prefix.
    let entry = package.join(ENTRY);
    if !entry.canonicalize().ok()?.starts_with(&root) || !entry.is_file() {
        return None;
    }
    let node = local
        .filter(|p| p.is_absolute())
        .map(|p| p.join("pi-node/current/node.exe"))
        .filter(|p| p.is_file())
        .or_else(|| {
            std::env::split_paths(env.path.as_ref()?)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("node.exe"))
                .find(|p| p.is_file())
        })?;
    Some(Install { entry, node })
}

pub(super) fn profile_path(canonical: &Path, entry: Option<&Path>) -> Option<PathBuf> {
    if !entry.is_some_and(|path| path.ends_with(ENTRY)) {
        // Standalone Pi already supports the canonical path, including long paths.
        return Some(canonical.to_owned());
    }
    let path = PathBuf::from(eva_factory::strip_verbatim_prefix(canonical.to_str()?));
    (path.is_absolute() && path.canonicalize().ok()? == canonical).then_some(path)
}

impl Install {
    pub(super) fn command(self, pinned: &Path) -> Result<Command, &'static str> {
        if self.entry != pinned {
            return Err(
                "Pi changed since the model was selected. Check the installation and retry.",
            );
        }
        let mut cmd = Command::new(self.node);
        cmd.arg(self.entry);
        Ok(cmd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn fixture(home: &Path) -> (BinEnv, PathBuf, PathBuf) {
        let shim = home.join(".pi/agent/bin/pi.cmd");
        let node = home.join("Node runtime/node.exe");
        let root = home.join(".pi/agent/install");
        let pkg = root.join("releases/1.2.3/node_modules").join(PACKAGE);
        fs::create_dir_all(shim.parent().unwrap()).unwrap();
        fs::create_dir_all(node.parent().unwrap()).unwrap();
        fs::create_dir_all(pkg.join("dist/bundle")).unwrap();
        fs::write(&node, "fixture only").unwrap();
        fs::write(&shim, "must never run").unwrap();
        fs::write(root.join("current-version"), "1.2.3\n").unwrap();
        fs::write(
            root.join("managed-install.json"),
            json!({
                "kind":"pi-managed-install","schemaVersion":1,"layout":"releases-v1",
                "entrypoint":{"type":"script","path":shim}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            pkg.join("package.json"),
            json!({
                "name":PACKAGE,"version":"1.2.3","bin":{"pi":ENTRY}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(pkg.join(ENTRY), "fixture only").unwrap();
        let env = BinEnv {
            home: Some(home.to_owned()),
            path: Some(node.parent().unwrap().as_os_str().to_owned()),
            ..Default::default()
        };
        (env, shim, pkg)
    }

    #[test]
    fn managed_pi_pins_the_versioned_cli_without_a_shell() {
        let scratch = tempfile::tempdir().unwrap();
        let home = scratch.path().join("Home with spaces");
        let (env, shim, pkg) = fixture(&home);
        let canonical = home.canonicalize().unwrap();
        let standalone = home.join("pi.exe");
        assert_eq!(
            profile_path(&canonical, Some(&standalone)).unwrap(),
            canonical
        );
        let entry = pkg.join(ENTRY);
        let private = profile_path(&canonical, Some(&entry)).unwrap();
        assert_eq!(
            private.canonicalize().unwrap(),
            home.canonicalize().unwrap()
        );
        assert!(!private.to_string_lossy().starts_with(r"\\?\"));
        assert!(profile_path(&home.join("missing"), Some(&entry)).is_none());
        let cmd = resolve(&env, &shim, None)
            .expect(MISSING)
            .command(&entry)
            .unwrap();
        assert_eq!(
            Path::new(cmd.get_program()),
            home.join("Node runtime/node.exe")
        );
        assert_eq!(
            cmd.get_args().map(Path::new).collect::<Vec<_>>(),
            [entry.as_path()]
        );
        assert!(resolve(&env, &shim, None).unwrap().command(&shim).is_err());
        let installed = home.join("pi-node/current/node.exe");
        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        fs::write(&installed, "fixture only").unwrap();
        assert_eq!(resolve(&env, &shim, Some(&home)).unwrap().node, installed);
    }

    #[test]
    fn managed_pi_rejects_other_shortcuts_and_inconsistent_installs() {
        let scratch = tempfile::tempdir().unwrap();
        let home = scratch.path();
        let (mut env, shim, pkg) = fixture(home);
        let other = home.join("pi.cmd");
        fs::copy(&shim, &other).unwrap();
        assert!(resolve(&env, &other, None).is_none());
        let path = env.path.take();
        assert!(resolve(&env, &shim, None).is_none());
        env.path = path;
        let root = home.join(".pi/agent/install");
        let current = root.join("current-version");
        for bad in ["..", "../1.2.3", "1.2.3/.", "1.2.4", &"1".repeat(150)] {
            fs::write(&current, bad).unwrap();
            assert!(resolve(&env, &shim, None).is_none());
        }
        fs::write(current, "1.2.3").unwrap();
        fs::write(
            pkg.join("package.json"),
            json!({
                "name":PACKAGE,"version":"1.2.3","bin":{"pi":"../another.js"}
            })
            .to_string(),
        )
        .unwrap();
        assert!(resolve(&env, &shim, None).is_none());
        fixture(home);
        fs::write(root.join("managed-install.json"), "{}").unwrap();
        assert!(resolve(&env, &shim, None).is_none());
    }
}
