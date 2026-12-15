//! Pi owns the generated directory and the entire device flow. Its status
//! identifies a provider in a profile, never a person or workspace.
use super::*;
use eva_terminal::{
    NativePtyBackend, PtyBackend, PtyEvent, PtyProcess, PtySize, PtySpawnSpec, PtySubscription,
};
use tempfile::TempDir;

const CODEX: &str = "openai-codex";
pub(super) const PROVIDERS: [&str; 3] = [CODEX, "xai", "kimi-coding"];
pub(super) const SIGN_IN: &str = "Sign in with a device code in a new Pi profile in Models.";
pub(super) const VERSION: &str =
    "Pi sign-in requires Pi 1.10.0 on macOS or Linux. You can also use an API connection.";
pub(super) const PRIVATE: &str =
    "Pi needs an isolated profile without custom settings. Add a new Pi profile in Models.";
const MODEL: &str = "Choose an available model for this Pi profile in Models.";

pub(super) fn provider(row: &Row) -> &str {
    row.pi_provider.as_deref().unwrap_or(CODEX)
}

pub(super) fn billing(row: &Row) -> &'static str {
    match provider(row) {
        CODEX => "ChatGPT plan via Pi",
        "xai" => "xAI plan via Pi",
        "kimi-coding" => "Kimi Code via Pi",
        _ => "",
    }
}

pub(super) fn profile(db: &EvaDb, row: &Row) -> Result<PathBuf> {
    if !cfg!(unix) || row.agent != "pi" || row.existing || !row.valid() {
        return Err(INVALID);
    }
    let dir = native::profile_dir(&db.data_dir(), &row.id, false)?;
    // No settings, alternate endpoints, extensions, MCP servers, skills or
    // links. Inspect directory entries only. Never open Pi's account files.
    for entry in std::fs::read_dir(&dir).map_err(|_| PRIVATE)? {
        let entry = entry.map_err(|_| PRIVATE)?;
        if !matches!(
            entry.file_name().to_str(),
            Some("auth.json" | "models-store.json")
        ) || !entry.file_type().is_ok_and(|t| t.is_file())
        {
            return Err(PRIVATE);
        }
    }
    Ok(dir)
}

fn home() -> Result<TempDir> {
    tempfile::Builder::new()
        .prefix("eva-pi-")
        .tempdir()
        .map_err(|_| PRIVATE)
}

fn bind(db: &EvaDb, row: &Row, cmd: &mut Command, home: &TempDir) -> Result<()> {
    profile(db, row)?;
    row.bind(db, cmd)?;
    let node = BinEnv::from_process()
        .resolve("node")
        .filter(|p| p.is_absolute());
    let paths = node
        .as_deref()
        .and_then(Path::parent)
        .into_iter()
        .chain([Path::new("/usr/bin"), Path::new("/bin")]);
    let path = std::env::join_paths(paths).map_err(|_| PRIVATE)?;
    cmd.current_dir(home.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("TMPDIR", home.path())
        .env("PATH", path)
        .env("SHELL", "/bin/sh")
        .env("TERM", "dumb")
        .env("NO_COLOR", "1")
        .env("NODE_DISABLE_COMPILE_CACHE", "1");
    Ok(())
}

async fn output(db: &EvaDb, row: &Row, bin: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let home = home()?;
    let mut cmd = Command::new(bin);
    bind(db, row, &mut cmd, &home)?;
    cmd.args(args);
    status::output(cmd).await
}

pub(super) async fn version(db: &EvaDb, row: &Row, bin: &Path) -> Result<()> {
    // The device prompt and the auth check schema are specific to this release.
    let bytes = output(db, row, bin, &["--version"]).await?;
    if bytes != b"1.10.0\n" {
        return Err(VERSION);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Check {
    status: String,
    provider: String,
    auth_type: String,
}

pub(super) async fn status(db: &EvaDb, row: &Row, bin: &Path) -> Result<Identity> {
    version(db, row, bin).await?;
    let bytes = output(
        db,
        row,
        bin,
        &["auth", "check", "--provider", provider(row), "--json"],
    )
    .await?;
    let check: Check = serde_json::from_slice(&bytes).map_err(|_| SIGN_IN)?;
    if check.status != "ready" || check.provider != provider(row) || check.auth_type != "oauth" {
        return Err(SIGN_IN);
    }
    // Pi reports no account identifier. A completed profile cannot be rebound.
    Ok(Identity {
        provider: check.provider,
        key: row.id.clone(),
    })
}

pub(super) fn valid_model(model: &str) -> bool {
    codex::valid_model(model) && !model.contains(':')
}

pub(super) async fn models(db: &EvaDb, row: &Row, bin: &Path) -> Result<Vec<String>> {
    let bytes = output(
        db,
        row,
        bin,
        &[
            "--offline",
            "--no-extensions",
            "--no-context-files",
            "--no-skills",
            "--no-prompt-templates",
            "--no-themes",
            "--no-approve",
            "--no-tools",
            "--no-mcp",
            "--list-models",
            provider(row),
        ],
    )
    .await?;
    let mut lines = std::str::from_utf8(&bytes).map_err(|_| MODEL)?.lines();
    if !lines.next().is_some_and(|s| {
        s.split_ascii_whitespace().eq([
            "provider", "model", "context", "max-out", "thinking", "images",
        ])
    }) {
        return Err(MODEL);
    }
    let mut models = Vec::new();
    for line in lines {
        let mut cols = line.split_ascii_whitespace();
        let listed = cols.next();
        let model = cols.next().filter(|s| valid_model(s)).ok_or(MODEL)?;
        if listed != Some(provider(row))
            || cols.count() != 4
            || models.len() >= 256
            || models.iter().any(|id| id == model)
        {
            return Err(MODEL);
        }
        models.push(model.to_owned());
    }
    if models.is_empty() {
        return Err(MODEL);
    }
    Ok(models)
}

pub(super) struct Chat {
    pub(super) model: String,
    home: TempDir,
}

impl Chat {
    pub(super) async fn prepare(db: &EvaDb, row: &Row, bin: &Path) -> Result<Self> {
        let (model, _) = choice(&conn(db)?, &row.id)?;
        if !valid_model(&model) || !models(db, row, bin).await?.contains(&model) {
            return Err(MODEL);
        }
        Ok(Self {
            model,
            home: home()?,
        })
    }

    pub(super) fn bind(&self, db: &EvaDb, row: &Row, cmd: &mut Command) -> Result<()> {
        bind(db, row, cmd, &self.home)?;
        cmd.args([
            "--provider",
            provider(row),
            "--model",
            &self.model,
            "--no-tools",
            "--no-mcp",
        ]);
        Ok(())
    }
}

// Pi's supported device login requires interactive stdin and stdout. This
// private PTY has no web-terminal ticket, audit sink, input or output relay.
pub(super) struct Device {
    _process: Box<dyn PtyProcess>,
    events: PtySubscription,
    _home: TempDir,
}

impl Device {
    pub(super) async fn launch(db: &EvaDb, row: &Row, bin: &Path) -> Result<(Self, Value)> {
        version(db, row, bin).await?;
        let home = home()?;
        let mut cmd = Command::new(bin);
        bind(db, row, &mut cmd, &home)?;
        let provider = provider(row);
        cmd.args(["auth", "login", provider, "--no-browser"]);
        let string = |v: &std::ffi::OsStr| v.to_str().map(str::to_owned).ok_or(PRIVATE);
        let spec = PtySpawnSpec {
            program: string(bin.as_os_str())?,
            args: cmd.get_args().map(string).collect::<Result<_>>()?,
            cwd: home.path().to_owned(),
            env_remove: std::env::vars_os()
                .map(|(k, _)| string(&k))
                .collect::<Result<_>>()?,
            env: cmd
                .get_envs()
                .map(|(k, v)| Ok((string(k)?, string(v.ok_or(PRIVATE)?)?)))
                .collect::<Result<_>>()?,
            size: PtySize {
                cols: 160,
                rows: 24,
            },
        };
        let process = NativePtyBackend.spawn(&spec).map_err(|_| LOGIN_FAILED)?;
        let mut events = process.attach();
        let mut bytes = std::mem::take(&mut events.initial_output);
        let lines = if provider == CODEX { 3 } else { 2 };
        while bytes.len() <= 4096 && events.exit_code.is_none() {
            if bytes.iter().filter(|&&b| b == b'\n').count() >= lines {
                let prompt = challenge(provider, &bytes)?;
                return Ok((
                    Self {
                        _process: process,
                        events,
                        _home: home,
                    },
                    prompt,
                ));
            }
            match events.receiver.recv().await {
                Ok(PtyEvent::Output(chunk)) => bytes.extend(chunk),
                _ => break,
            }
        }
        Err(LOGIN_FAILED)
    }

    pub(super) async fn finished(&mut self) -> Result<()> {
        let mut size = 0;
        while size <= 16384 {
            match self.events.receiver.recv().await {
                Ok(PtyEvent::Output(chunk)) => size += chunk.len(),
                Ok(PtyEvent::Exit(0)) => return Ok(()),
                _ => break,
            }
        }
        Err(LOGIN_FAILED)
    }
}

fn challenge(provider: &str, bytes: &[u8]) -> Result<Value> {
    let mut lines = std::str::from_utf8(bytes)
        .map_err(|_| LOGIN_FAILED)?
        .lines();
    let target = match provider {
        CODEX
            if lines.next()
                == Some("Select OpenAI Codex login method: Device code login (headless)") =>
        {
            "https://auth.openai.com/codex/device"
        }
        "xai" => "https://accounts.x.ai/oauth2/device",
        "kimi-coding" => "https://www.kimi.com/code",
        _ => return Err(LOGIN_FAILED),
    };
    let (link, code) = lines
        .next()
        .and_then(|line| line.strip_prefix("Open ")?.split_once(" and enter code: "))
        .ok_or(LOGIN_FAILED)?;
    // Pi can display a verification_uri_complete for xAI and Kimi. Accept
    // only the matching public device code. Never forward a query string.
    if (link != target && (provider == CODEX || link != format!("{target}?user_code={code}")))
        || lines.next() != Some("Waiting for authentication...")
        || lines.next().is_some()
    {
        return Err(LOGIN_FAILED);
    }
    codex::device_challenge(target, code)
}
