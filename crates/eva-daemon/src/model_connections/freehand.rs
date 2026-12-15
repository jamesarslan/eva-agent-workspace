//! A single Eva-owned FreeHand profile. ACP uses the profile defaults only
//! for session/new. On session/load it reads the saved session config instead.
//! This isolates configuration, not commands. FreeHand tools run as the user.

// Only shared API sessions use this private on-disk contract. Check the
// actual ACP peer before requesting session/new or session/load.
pub(crate) fn check_version(version: &serde_json::Value) -> Result<(), String> {
    if version == "0.1.5" {
        return Ok(());
    }
    Err("This model connection requires FreeHand 0.1.5 with ACP. No prompt was sent.".into())
}

// ACP may return an empty result object for session/load. A missing
// result or a different conversation is not a successful load.
pub(crate) fn loaded(frame: &serde_json::Value, expected: &str) -> bool {
    frame["jsonrpc"] == "2.0"
        && frame.get("error").is_none()
        && frame["result"].is_object()
        && frame["result"]
            .get("sessionId")
            .is_none_or(|v| v.as_str() == Some(expected))
}

pub(crate) fn check_update(frame: &mut serde_json::Value, base: &str, sid: &str) -> bool {
    if frame["jsonrpc"] != "2.0" || super::scrub(frame, base).is_err() {
        return false;
    }
    if frame["method"] == "session/update" {
        return frame["params"]["sessionId"] == sid;
    }
    frame.get("id").is_some()
        && (frame.get("error").is_some()
            || matches!(
                frame["result"]["stopReason"].as_str(),
                Some("end_turn" | "cancelled" | "refusal" | "max_turn_requests" | "max_tokens")
            ))
}

#[cfg(unix)]
pub(crate) use unix::{prepare, verify};

#[cfg(not(unix))]
pub(crate) fn prepare(
    _: &mut std::process::Command,
    _: &std::path::Path,
    _: &str,
    _: &str,
    _: &std::path::Path,
    _: Option<&str>,
) -> Result<(), String> {
    Err("Run Eva and FreeHand together on Linux, macOS or WSL.".into())
}

#[cfg(not(unix))]
pub(crate) fn verify(
    _: &std::path::Path,
    _: &str,
    _: &str,
    _: &std::path::Path,
    _: &str,
) -> Result<(), String> {
    Err("Run Eva and FreeHand together on Linux, macOS or WSL.".into())
}

#[cfg(unix)]
mod unix {
    use super::super::omp::relay_segment;
    #[cfg(test)]
    use super::super::MODEL;
    use serde_json::{json, Value};
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, Read};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const HOLD: &str = "Could not verify this private FreeHand session. Close any other copy or start a new session.";
    const MAX_CONFIG: u64 = 32 * 1024;

    fn require(ok: bool) -> io::Result<()> {
        if ok {
            Ok(())
        } else {
            Err(io::ErrorKind::InvalidData.into())
        }
    }

    fn settings(base: &str, model: &str) -> Value {
        json!({
            "provider": "openai-chat", "model": model, "api_base": base,
            "auth": "none", "api_key_env": null, "session_titles": "off", "next_question": false,
            "request_max_retries": 0, "stream_max_retries": 0, "retry_budget_s": 0,
            "unbounded_connection_retries": false
        })
    }

    // Only the known ACP session schema can be re-pinned. In particular no
    // gateway, request extras, project trust or provider overrides can ride along.
    fn session_settings(base: &str, model: &str, cwd: &Path, window: &Value) -> Value {
        let mut cfg = settings(base, model);
        cfg.as_object_mut().unwrap().remove("session_titles");
        cfg["workdir"] = json!(cwd);
        cfg["max_turns"] = Value::Null;
        cfg["reasoning_effort"] = json!("high");
        cfg["reasoning_summary"] = json!("auto");
        cfg["progress_updates"] = json!(true);
        cfg["gateway"] = Value::Null;
        cfg["connection_id"] = json!("current");
        cfg["context_window"] = window.clone();
        cfg["model_defaults"] = json!({
            "reasoning_effort":"high", "context_window":null, "max_output_tokens":null,
            "image_max_bytes":null, "request_extra":null, "service_tier":null
        });
        cfg["project_instructions"] = json!(false);
        cfg
    }

    fn sid_ok(id: &str) -> bool {
        // FreeHand creates YYYYMMDD-HHMMSS- plus six lowercase hex digits.
        id.len() == 22
            && id.bytes().enumerate().all(|(i, b)| match i {
                8 | 15 => b == b'-',
                16.. => b.is_ascii_hexdigit() && !b.is_ascii_uppercase(),
                _ => b.is_ascii_digit(),
            })
    }

    fn store(path: &Path, value: &Value) -> io::Result<()> {
        let temp = path.with_file_name(format!(".eva-{}", uuid::Uuid::new_v4()));
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        let result = (|| {
            serde_json::to_writer(&mut f, value)?;
            f.sync_all()?;
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    struct Profile<'a> {
        home: &'a Path,
        model: &'a str,
        cwd: PathBuf,
        owner: u32,
    }

    impl<'a> Profile<'a> {
        fn open(home: &'a Path, cwd: &Path, base: &str, model: &'a str) -> io::Result<Self> {
            let workspace = home.parent().ok_or(io::ErrorKind::InvalidInput)?;
            let id = workspace
                .file_name()
                .and_then(|v| v.to_str())
                .and_then(|v| v.strip_prefix("ws_"));
            require(
                home.ends_with("freehand")
                    && workspace
                        .parent()
                        .is_some_and(|p| p.ends_with("model-sessions"))
                    && id.is_some_and(|v| {
                        v.len() == 10
                            && v.bytes()
                                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    })
                    && relay_segment(base).is_some()
                    && home.is_absolute()
                    && cwd.is_absolute(),
            )?;
            let cwd = fs::canonicalize(cwd)?;
            let m = fs::symlink_metadata(home)?;
            require(
                m.is_dir()
                    && m.mode() & 0o777 == 0o700
                    && m.uid() == workspace.metadata()?.uid()
                    && fs::canonicalize(home)? == home
                    && cwd.is_dir()
                    && cwd.to_str().is_some()
                    && !cwd.starts_with(home)
                    && !home.starts_with(&cwd),
            )?;
            Ok(Self {
                home,
                model,
                cwd,
                owner: m.uid(),
            })
        }

        fn member(&self, path: &Path) -> io::Result<fs::Metadata> {
            let m = fs::symlink_metadata(path)?;
            require(
                m.uid() == self.owner
                    && m.mode() & 0o022 == 0
                    && (m.is_dir() || (m.is_file() && m.nlink() == 1)),
            )?;
            Ok(m)
        }

        fn file(&self, path: &Path) -> io::Result<File> {
            let before = self.member(path)?;
            require(before.is_file() && before.len() <= MAX_CONFIG)?;
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)?;
            let m = file.metadata()?;
            require(m.dev() == before.dev() && m.ino() == before.ino())?;
            Ok(file)
        }

        fn read(&self, path: &Path) -> io::Result<Value> {
            let mut raw = Vec::new();
            self.file(path)?
                .take(MAX_CONFIG + 1)
                .read_to_end(&mut raw)?;
            require(raw.len() as u64 <= MAX_CONFIG)?;
            Ok(serde_json::from_slice(&raw)?)
        }

        // Check the whole tree once before loading saved history. Subsequent
        // turns check only profile, session identity and route, independent of history size.
        fn history(&self) -> io::Result<()> {
            let mut dirs = vec![self.home.to_owned()];
            while let Some(dir) = dirs.pop() {
                for entry in fs::read_dir(dir)? {
                    let path = entry?.path();
                    if self.member(&path)?.is_dir() {
                        dirs.push(path);
                    }
                }
            }
            Ok(())
        }

        fn session(&self, sid: &str) -> io::Result<PathBuf> {
            require(sid_ok(sid))?;
            for entry in fs::read_dir(self.home)? {
                let item = entry?;
                require(matches!(
                    item.file_name().to_str(),
                    Some("config.json" | "sessions" | "trace" | "snapshots" | "tmp")
                ))?;
                self.member(&item.path())?;
            }
            let sessions = self.home.join("sessions");
            require(self.member(&sessions)?.is_dir())?;
            let mut ids = fs::read_dir(&sessions)?;
            require(
                ids.next()
                    .transpose()?
                    .is_some_and(|e| e.file_name() == sid)
                    && ids.next().is_none(),
            )?;
            let path = sessions.join(sid);
            require(self.member(&path)?.is_dir() && self.member(&path.join(".state"))?.is_dir())?;
            let info = self.read(&path.join("session.json"))?;
            require(
                info["id"] == sid
                    && info["cwd"] == json!(self.cwd)
                    && info["project"] == info["cwd"]
                    && info["interactive"] == true
                    && info["acp_mcp_names"] == json!([])
                    && info.get("worktree").is_none(),
            )?;
            Ok(path)
        }

        fn check(&self, dir: &Path, base: &str) -> io::Result<Value> {
            require(self.read(&self.home.join("config.json"))? == settings(base, self.model))?;
            let session = self.read(&dir.join("config.json"))?;
            // FreeHand 0.1.5 derives this one scalar from its offline model
            // catalog (modelmetadata.clean), or null for an unknown model.
            let window = &session["context_window"];
            require(window.is_null() || matches!(window.as_u64(), Some(1..=100_000_000)))?;
            require(session == session_settings(base, self.model, &self.cwd, window))?;
            Ok(session)
        }

        fn pin(&self, base: &str, resume: Option<&str>) -> io::Result<()> {
            let config = self.home.join("config.json");
            if let Some(sid) = resume {
                let dir = self.session(sid)?;
                let lock = self.file(&dir.join(".state/acp.lock"))?;
                lock.try_lock()?;
                self.history()?;
                let prior = self.read(&config)?;
                let old = prior["api_base"]
                    .as_str()
                    .ok_or(io::ErrorKind::InvalidData)?;
                require(relay_segment(old).is_some() && relay_segment(old) != relay_segment(base))?;
                let mut session = self.check(&dir, old)?;
                // No transcript or trust edit. A partial replacement fails the
                // matching-config check on the next launch, before any input.
                session["api_base"] = json!(base);
                store(&dir.join("config.json"), &session)?;
                store(&config, &settings(base, self.model))?;
                self.check(&dir, base).map(|_| ())
            } else {
                require(fs::read_dir(self.home)?.next().is_none())?;
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(self.home.join("tmp"))?;
                store(&config, &settings(base, self.model))
            }
        }
    }

    pub(crate) fn prepare(
        cmd: &mut Command,
        home: &Path,
        base: &str,
        model: &str,
        cwd: &Path,
        resume: Option<&str>,
    ) -> Result<(), String> {
        let level = cmd
            .get_envs()
            .find(|(k, _)| *k == "EVA_WORK_LEVEL")
            .and_then(|(_, v)| v)
            .map(|s| s.to_owned());
        if level.as_deref().is_some_and(|s| s != "turbo")
            || !Path::new(cmd.get_program()).is_absolute()
            || cmd.get_current_dir() != Some(cwd)
            || !cmd.get_args().eq(["acp"])
        {
            return Err(
                "Use a direct FreeHand launch with the default preset for this model connection."
                    .into(),
            );
        }
        let profile = Profile::open(home, cwd, base, model).map_err(|_| HOLD)?;
        profile.pin(base, resume).map_err(|_| HOLD)?;
        // The local route never enters argv or the environment. Avoid inheriting
        // credentials, proxy settings, user Python packages and shell hooks.
        cmd.env_clear()
            .current_dir(&profile.cwd)
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("FREEHAND_HOME", home)
            .env("TMPDIR", home.join("tmp"))
            .env("PWD", &profile.cwd)
            .env("PYTHONNOUSERSITE", "1")
            .env("PYTHONSAFEPATH", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("NO_PROXY", "*")
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "en_US.UTF-8")
            .env("EVA_STARTED_BY_EVA", "1");
        if let Some(level) = level {
            cmd.env("EVA_WORK_LEVEL", level);
        }
        Ok(())
    }

    pub(crate) fn verify(home: &Path, base: &str, model: &str, cwd: &Path, sid: &str) -> Result<(), String> {
        let profile = Profile::open(home, cwd, base, model).map_err(|_| HOLD)?;
        profile
            .session(sid)
            .and_then(|dir| profile.check(&dir, base))
            .map(|_| ())
            .map_err(|_| HOLD.to_owned())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::{symlink, PermissionsExt};

        const SID: &str = "20260701-120000-abcdef";
        fn base(letter: char) -> String {
            format!(
                "http://127.0.0.1:49153/{}/v1",
                letter.to_string().repeat(43)
            )
        }

        struct Demo {
            root: PathBuf,
            home: PathBuf,
            cwd: PathBuf,
            dir: PathBuf,
        }
        impl Drop for Demo {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.root);
            }
        }
        impl Demo {
            fn new() -> Self {
                let root = std::env::temp_dir()
                    .canonicalize()
                    .unwrap()
                    .join(format!("eva-freehand-{}", uuid::Uuid::new_v4()));
                let home = root.join("model-sessions/ws_0123456789/freehand");
                let cwd = root.join("demo's workspace");
                let dir = home.join("sessions").join(SID);
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&home)
                    .unwrap();
                fs::create_dir(&cwd).unwrap();
                Self {
                    root,
                    home,
                    cwd,
                    dir,
                }
            }
            fn cmd(&self) -> Command {
                let mut cmd = Command::new(self.root.join("demo-cli"));
                cmd.arg("acp")
                    .current_dir(&self.cwd)
                    .env("EVA_WORK_LEVEL", "turbo")
                    .env("HTTP_PROXY", "unused")
                    .env("PYTHONPATH", "unused");
                cmd
            }
            fn launch(&self, base: &str, sid: Option<&str>) -> Result<Command, String> {
                let mut cmd = self.cmd();
                prepare(&mut cmd, &self.home, base, MODEL, &self.cwd, sid)?;
                Ok(cmd)
            }
            fn session(&self) {
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(self.dir.join(".state"))
                    .unwrap();
                File::create(self.dir.join(".state/acp.lock")).unwrap();
                store(
                    &self.dir.join("config.json"),
                    &session_settings(&base('a'), MODEL, &self.cwd, &json!(200000)),
                )
                .unwrap();
                store(
                    &self.dir.join("session.json"),
                    &json!({"id":SID,"interactive":true,
                    "cwd":self.cwd,"project":self.cwd,"acp_mcp_names":[]}),
                )
                .unwrap();
                fs::write(self.dir.join("transcript.json"), b"[]\n").unwrap();
            }
            fn saved() -> Self {
                let x = Self::new();
                x.launch(&base('a'), None).unwrap();
                x.session();
                x
            }
        }

        #[test]
        fn private_launch_and_repin_preserve_history() {
            let x = Demo::new();
            let cmd = x.launch(&base('a'), None).unwrap();
            assert!(cmd.get_args().eq(["acp"]));
            let env: std::collections::BTreeMap<_, _> = cmd
                .get_envs()
                .map(|(k, v)| (k.to_str().unwrap(), v.unwrap()))
                .collect();
            assert_eq!(env["FREEHAND_HOME"], x.home);
            assert_eq!(env["HOME"], x.home);
            assert!(!env.contains_key("HTTP_PROXY") && !env.contains_key("PYTHONPATH"));
            assert!(!env
                .values()
                .any(|v| v.to_string_lossy().contains(&base('a'))));
            x.session();
            verify(&x.home, &base('a'), MODEL, &x.cwd, SID).unwrap();
            assert!(x.launch(&base('a'), Some(SID)).is_err());
            assert!(x.launch(&base('b'), None).is_err());
            let meta = fs::read(x.dir.join("session.json")).unwrap();
            x.launch(&base('b'), Some(SID)).unwrap();
            assert!(verify(&x.home, &base('a'), MODEL, &x.cwd, SID).is_err());
            verify(&x.home, &base('b'), MODEL, &x.cwd, SID).unwrap();
            for dir in [&x.home, &x.dir] {
                let file = dir.join("config.json");
                assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
                let cfg: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
                assert_eq!(cfg["api_base"], base('b'));
                assert_eq!(cfg["auth"], "none");
                assert_eq!(cfg["provider"], "openai-chat");
                assert_eq!(cfg["model"], "openrouter/free");
                assert_eq!(cfg["request_max_retries"], 0);
                assert_eq!(cfg["stream_max_retries"], 0);
                assert_eq!(cfg["unbounded_connection_retries"], false);
            }
            assert_eq!(fs::read(x.dir.join("session.json")).unwrap(), meta);
            assert_eq!(fs::read(x.dir.join("transcript.json")).unwrap(), b"[]\n");
        }

        #[test]
        fn freehand_catalog_and_unknown_models_preserve_metadata_on_resume() {
            // FreeHand 0.1.5 ACP session/new for gpt-4o, openrouter/free,
            // and an unlisted compatible model, respectively.
            for window in [json!(128000), json!(200000), Value::Null] {
                let x = Demo::saved();
                let path = x.dir.join("config.json");
                let mut session: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                session["context_window"] = window;
                assert_eq!(
                    session["model_defaults"].get("image_max_bytes"),
                    Some(&Value::Null)
                );
                store(&path, &session).unwrap();
                verify(&x.home, &base('a'), MODEL, &x.cwd, SID).unwrap();
                x.launch(&base('b'), Some(SID)).unwrap();
                session["api_base"] = json!(base('b'));
                let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                assert_eq!(saved, session);
                verify(&x.home, &base('b'), MODEL, &x.cwd, SID).unwrap();
            }
        }

        #[test]
        fn freehand_rejects_malformed_metadata_and_nested_overrides_before_repin() {
            let x = Demo::saved();
            let path = x.dir.join("config.json");
            let good: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            let profile = fs::read(x.home.join("config.json")).unwrap();
            for (key, value) in [
                ("context_window", json!(0)),
                ("context_window", json!(-1)),
                ("context_window", json!(100_000_001)),
                ("context_window", json!(1.5)),
                ("context_window", json!("128000")),
                ("context_window", json!({})),
                ("image_max_bytes", json!(0)),
                ("request_extra", json!({"model":"other"})),
                ("unknown_field", Value::Null),
            ] {
                let mut changed = good.clone();
                if key == "context_window" {
                    changed[key] = value;
                } else {
                    changed["model_defaults"][key] = value;
                }
                store(&path, &changed).unwrap();
                assert!(verify(&x.home, &base('a'), MODEL, &x.cwd, SID).is_err());
                assert!(x.launch(&base('b'), Some(SID)).is_err());
            }
            for (scope, key) in [("", "context_window"), ("/model_defaults", "image_max_bytes")] {
                let mut missing = good.clone();
                missing
                    .pointer_mut(scope)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(key);
                store(&path, &missing).unwrap();
                assert!(verify(&x.home, &base('a'), MODEL, &x.cwd, SID).is_err());
                assert!(x.launch(&base('b'), Some(SID)).is_err());
            }
            assert_eq!(fs::read(x.home.join("config.json")).unwrap(), profile);
        }

        #[test]
        fn reject_mixed_profiles_before_writing() {
            let x = Demo::new();
            let mut other = x.cmd();
            other.arg("--model");
            assert!(prepare(&mut other, &x.home, &base('a'), MODEL, &x.cwd, None).is_err());
            let mut lower = x.cmd();
            lower.env("EVA_WORK_LEVEL", "safe");
            assert!(prepare(&mut lower, &x.home, &base('a'), MODEL, &x.cwd, None).is_err());
            assert!(x.launch("http://127.0.0.1:8080/v1", None).is_err());
            assert!(x.launch(&base('a'), Some("../bad")).is_err());
            assert!(prepare(
                x.cmd().current_dir(&x.root),
                &x.home,
                &base('a'),
                MODEL,
                &x.root,
                None
            )
            .is_err());
            fs::set_permissions(&x.home, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(x.launch(&base('a'), None).is_err());
            fs::set_permissions(&x.home, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(fs::read_dir(&x.home).unwrap().next().is_none());
            let config = x.home.join("config.json");
            fs::write(&config, b"existing").unwrap();
            assert!(x.launch(&base('a'), None).is_err());
            assert_eq!(fs::read(config).unwrap(), b"existing");
        }

        #[test]
        fn reject_changed_routes_identity_and_trust_on_load_and_each_turn() {
            let x = Demo::saved();
            let profile = x.home.join("config.json");
            let expected = fs::read(&profile).unwrap();
            for (file, key, value) in [
                ("config.json", "model", json!("different")),
                ("config.json", "provider", json!("other")),
                ("config.json", "gateway", json!({})),
                ("config.json", "api_base", json!(base('c'))),
                ("config.json", "api_key_env", json!("OTHER_ENV")),
                ("config.json", "auth", json!("auto")),
                ("config.json", "project_instructions", json!(true)),
                ("config.json", "request_extra", json!({"model":"other"})),
                ("config.json", "workdir", json!(x.root)),
                ("session.json", "id", json!("20260701-120000-000000")),
                ("session.json", "cwd", json!(x.root)),
                ("session.json", "acp_mcp_names", json!(["demo"])),
            ] {
                let path = x.dir.join(file);
                let good = fs::read(&path).unwrap();
                let mut changed: Value = serde_json::from_slice(&good).unwrap();
                changed[key] = value;
                store(&path, &changed).unwrap();
                let before = fs::read(&path).unwrap();
                assert!(verify(&x.home, &base('a'), MODEL, &x.cwd, SID).is_err());
                assert!(x.launch(&base('b'), Some(SID)).is_err());
                assert_eq!(fs::read(&path).unwrap(), before);
                assert_eq!(fs::read(&profile).unwrap(), expected);
                fs::write(&path, good).unwrap();
            }
            fs::write(&profile, b"{}").unwrap();
            assert!(x.launch(&base('b'), Some(SID)).is_err());
        }

        #[test]
        fn reject_busy_or_linked_session_without_following_it() {
            let x = Demo::saved();
            let lock = File::open(x.dir.join(".state/acp.lock")).unwrap();
            lock.try_lock().unwrap();
            assert!(x.launch(&base('b'), Some(SID)).is_err());
            drop(lock);
            for name in ["config.json", "session.json", "transcript.json"] {
                let file = x.dir.join(name);
                let elsewhere = x.root.join(name);
                let before = fs::read(&file).unwrap();
                fs::hard_link(&file, &elsewhere).unwrap();
                assert!(x.launch(&base('b'), Some(SID)).is_err());
                fs::remove_file(&file).unwrap();
                symlink(&elsewhere, &file).unwrap();
                assert!(x.launch(&base('b'), Some(SID)).is_err());
                assert_eq!(fs::read(&elsewhere).unwrap(), before);
                fs::remove_file(&file).unwrap();
                fs::rename(&elsewhere, &file).unwrap();
            }
            let moved = x.root.join("outside");
            fs::rename(&x.dir, &moved).unwrap();
            symlink(&moved, &x.dir).unwrap();
            assert!(verify(&x.home, &base('a'), MODEL, &x.cwd, SID).is_err());
            assert!(x.launch(&base('b'), Some(SID)).is_err());
        }
    }
}
