//! Claude Code's SSH sign-in. Only the printed, manual sign-in link may
//! leave the process. The CLI accepts one code on stdin and keeps the login.
use super::*;
use std::process::Stdio;
use tokio::{
    io::{self, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Child,
    sync::oneshot,
};

pub(super) fn eligible(row: &Row) -> bool {
    // A signed-out profile keeps its fingerprint. record() requires the
    // same account before it can become ready again.
    row.agent == "claude"
        && !row.existing
        && (row.state == "sign_in" || (row.state == "saved" && row.fingerprint.is_none()))
        && native::matches_profile(&row.id, &row.agent, row.profile.as_deref())
}

pub(super) struct Prompt {
    state: String,
    send: Option<oneshot::Sender<String>>,
}

fn component(s: &str) -> bool {
    (8..=512).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

impl Prompt {
    pub(super) fn submit(&mut self, code: String) -> Result<()> {
        let (value, state) = code.split_once('#').unwrap_or((&code, &self.state));
        if code.len() > 512 || !component(value) || value.starts_with("sk-") || state != self.state
        {
            return Err(INVALID);
        }
        self.send
            .take()
            .ok_or(EXPIRED)?
            .send(code)
            .map_err(|_| EXPIRED)
    }
}

fn challenge(raw: &str) -> Result<(String, String)> {
    // Never edit the CLI's URL or relay its local browser callback.
    let page = raw.split_once('?').ok_or(LOGIN_FAILED)?.0;
    if !matches!(
        page,
        "https://claude.com/cai/oauth/authorize" | "https://claude.ai/oauth/authorize"
    ) || raw.len() > 8192
        || raw.contains(['#', '\\'])
        || !raw.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(LOGIN_FAILED);
    }
    let url = url::Url::parse(raw).map_err(|_| LOGIN_FAILED)?;
    let mut fields = HashMap::new();
    for (key, value) in url.query_pairs() {
        let valid = match key.as_ref() {
            "code" => value == "true",
            "response_type" => value == "code",
            "client_id" | "state" | "code_challenge" => component(&value),
            "code_challenge_method" => value == "S256",
            "scope" => {
                !value.is_empty()
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b":_- ".contains(&b))
            }
            "redirect_uri" => matches!(
                value.as_ref(),
                "https://platform.claude.com/oauth/code/callback"
                    | "https://console.anthropic.com/oauth/code/callback"
            ),
            _ => false,
        };
        if !valid || fields.insert(key, value).is_some() {
            return Err(LOGIN_FAILED);
        }
    }
    if fields.len() != 8 {
        return Err(LOGIN_FAILED);
    }
    Ok((raw.to_owned(), fields["state"].to_string()))
}

// Bound both pipes independently. Discard diagnostics and any unfinished URL.
async fn link(stream: impl AsyncRead + Unpin) -> Option<Result<(String, String)>> {
    let mut stream = BufReader::new(stream.take(16 * 1024));
    let mut line = Vec::new();
    while stream.read_until(b'\n', &mut line).await.ok()? != 0 {
        if !line.ends_with(b"\n") {
            return Some(Err(LOGIN_FAILED));
        }
        if let Ok(text) = std::str::from_utf8(&line) {
            if let Some(raw) = text
                .split_ascii_whitespace()
                .find(|s| s.starts_with("https://"))
            {
                return Some(challenge(raw));
            }
        }
        line.clear();
    }
    None
}

pub(super) struct Login {
    child: Child,
    receive: oneshot::Receiver<String>,
}

impl Login {
    pub(super) async fn launch(
        db: &EvaDb,
        row: &Row,
        bin: &Path,
    ) -> Result<(Self, String, Prompt)> {
        let mut cmd = native::login_command(
            bin,
            &db.data_dir(),
            &row.id,
            &row.agent,
            row.profile.as_deref(),
            false,
        )?;
        crate::hide_console_window(&mut cmd);
        // Ask for the full manual URL so we can check the redirect and state.
        cmd.env("CLAUDE_CODE_FULL_SIGN_IN_LINK", "1")
            .env("BROWSER", "true")
            .env("TERM", "dumb")
            .env("NO_COLOR", "1")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY");
        let mut child = tokio::process::Command::from(cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| LOGIN_FAILED)?;
        let (url, state) = tokio::select! {
            Some(r) = link(child.stdout.as_mut().ok_or(LOGIN_FAILED)?) => r?,
            Some(r) = link(child.stderr.as_mut().ok_or(LOGIN_FAILED)?) => r?,
            else => return Err(LOGIN_FAILED),
        };
        let (send, receive) = oneshot::channel();
        Ok((
            Self { child, receive },
            url,
            Prompt {
                state,
                send: Some(send),
            },
        ))
    }

    pub(super) async fn finish(&mut self) -> Result<()> {
        let mut input = self.child.stdin.take().ok_or(LOGIN_FAILED)?;
        let mut output = self.child.stdout.take().ok_or(LOGIN_FAILED)?;
        let mut error = self.child.stderr.take().ok_or(LOGIN_FAILED)?;
        let mut out = io::sink();
        let mut err = io::sink();
        // Discard both streams, including any echo. An exit before the code
        // is sent is not a successful login, even if the exit status is zero.
        let mut submitted = false;
        loop {
            tokio::select! {
                biased;
                status = self.child.wait() => {
                    return if submitted && status.is_ok_and(|s| s.success()) { Ok(()) } else { Err(LOGIN_FAILED) };
                }
                result = &mut self.receive, if !submitted => {
                    let mut code = result.map_err(|_| EXPIRED)?;
                    code.push('\n');
                    input.write_all(code.as_bytes()).await.map_err(|_| LOGIN_FAILED)?;
                    submitted = true;
                }
                Err(_) = io::copy(&mut output, &mut out) => return Err(LOGIN_FAILED),
                Err(_) = io::copy(&mut error, &mut err) => return Err(LOGIN_FAILED),
            }
        }
    }
}
