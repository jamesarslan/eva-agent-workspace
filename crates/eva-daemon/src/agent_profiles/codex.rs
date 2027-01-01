//! Codex app-server uses stdio only. Pi uses its private device terminal.
//! Claude can accept its one-time code over stdin. All methods, including
//! desktop browser sign-in, share owner-bound cancellation, lease and expiry.
use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    sync::oneshot,
    time::{timeout, Instant},
};

const LIFETIME: Duration = Duration::from_secs(600);
const START: Duration = Duration::from_secs(25);
const MAX_LINE: u64 = 128 * 1024;
struct Client {
    _child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Client {
    async fn start(mut cmd: Command) -> Result<Self> {
        cmd.args(["app-server", "--listen", "stdio://"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = tokio::process::Command::from(cmd)
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| NOT_INSTALLED)?;
        let mut client = Self {
            input: child.stdin.take().ok_or(LOGIN_FAILED)?,
            output: BufReader::new(child.stdout.take().ok_or(LOGIN_FAILED)?),
            _child: child,
        };
        client.request(1,"initialize",json!({"clientInfo":{"name":"eva","title":"Eva","version":env!("CARGO_PKG_VERSION")}})).await?;
        client.send(json!({"method":"initialized"})).await?;
        Ok(client)
    }
    async fn send(&mut self, frame: Value) -> Result<()> {
        let mut buf = serde_json::to_vec(&frame).map_err(|_| LOGIN_FAILED)?;
        buf.push(b'\n');
        self.input.write_all(&buf).await.map_err(|_| LOGIN_FAILED)
    }
    async fn next(&mut self) -> Result<Value> {
        let mut line = Vec::new();
        let size = (&mut self.output)
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| LOGIN_FAILED)?;
        if size == 0 || size as u64 > MAX_LINE || line.last() != Some(&b'\n') {
            return Err(LOGIN_FAILED);
        }
        serde_json::from_slice(&line).map_err(|_| LOGIN_FAILED)
    }
    async fn request(&mut self, id: i64, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"id":id,"method":method,"params":params}))
            .await?;
        for _ in 0..64 {
            let mut msg = self.next().await?;
            if msg["id"] == id {
                if msg.get("error").is_some() || !msg["result"].is_object() {
                    return Err(LOGIN_FAILED);
                }
                return Ok(msg["result"].take());
            }
        }
        Err(LOGIN_FAILED)
    }
    async fn read(&mut self) -> Result<Identity> {
        let account = self
            .request(2, "account/read", json!({"refreshToken":false}))
            .await?;
        identify(&account)
    }
    async fn finished(&mut self, login: &str) -> Result<()> {
        for _ in 0..512 {
            let message = self.next().await?;
            if message["method"] == "account/login/completed"
                && message["params"]["loginId"] == login
            {
                if message["params"]["success"] == true {
                    return Ok(());
                }
                return Err(LOGIN_FAILED);
            }
        }
        Err(LOGIN_FAILED)
    }
    async fn cancel(&mut self, login: &str) {
        let _ = timeout(
            Duration::from_secs(2),
            self.request(4, "account/login/cancel", json!({"loginId":login})),
        )
        .await;
    }
}
pub(super) fn identify(result: &Value) -> Result<Identity> {
    let a = &result["account"];
    if a["type"] != "chatgpt" {
        return Err(SIGN_IN);
    }
    status::subject(
        "chatgpt",
        result["userId"].as_str().or_else(|| a["email"].as_str()),
        a["workspaceName"].as_str(),
    )
}
pub(super) async fn status(cmd: Command) -> Result<Identity> {
    Client::start(cmd).await?.read().await
}

pub(super) fn valid_model(id: &str) -> bool {
    id.len() <= 128 && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
}

pub(super) struct Model {
    id: String,
    label: String,
    efforts: Vec<&'static str>,
    default_effort: &'static str,
}
impl Model {
    /// Codex also has `ultra`, which starts helper agents by itself. Eva leaves it out: a choice
    /// about thinking should not start more work.
    fn read(row: &Value) -> Option<Self> {
        let id = row["model"].as_str().or_else(|| row["id"].as_str()).filter(|id| valid_model(id))?;
        let known = |value: &Value| eva_router::EFFORT_LEVELS.into_iter().find(|l| value == l);
        let offered = row["supportedReasoningEfforts"].as_array().map_or(&[][..], Vec::as_slice);
        Some(Self {
            id: id.to_owned(),
            label: row["displayName"].as_str().filter(|s| (1..=80).contains(&s.len()) && !s.chars().any(char::is_control))
                .unwrap_or(id).to_owned(),
            efforts: offered.iter().filter_map(|e| known(&e["reasoningEffort"])).collect(),
            default_effort: known(&row["defaultReasoningEffort"]).unwrap_or_default(),
        })
    }
    pub(super) fn view(&self) -> Value {
        json!({"id":self.id,"label":self.label,"efforts":self.efforts,"default_effort":self.default_effort})
    }
}

pub(super) async fn models(cmd: Command) -> Result<Vec<Model>> {
    timeout(START, async {
        let mut client = Client::start(cmd).await?;
        let mut cursor = Value::Null;
        let mut models: Vec<Model> = Vec::new();
        let mut for_native = Vec::new();
        for id in 3..35 {
            let result = client.request(id, "model/list", json!({
                "cursor": cursor, "limit": 25, "includeHidden": false
            })).await?;
            for row in result["data"].as_array().ok_or(LOGIN_FAILED)? {
                let Some(model) = Model::read(row) else { continue };
                if row["hidden"] != true && !models.iter().any(|m| m.id == model.id) {
                    models.push(model);
                    for_native.extend(eva_turns::codex::ModelInfo::read(row));
                }
            }
            cursor = result["nextCursor"].clone();
            if cursor.is_null() || cursor == "" {
                eva_turns::learn_chatgpt_models(&for_native);
                return Ok(models);
            }
            if !cursor.is_string() { return Err(LOGIN_FAILED); }
        }
        Err(LOGIN_FAILED)
    }).await.map_err(|_| TIMEOUT)?
}

pub(super) fn challenge(v: &Value, device: bool) -> Result<Value> {
    let kind = if device {
        "chatgptDeviceCode"
    } else {
        "chatgpt"
    };
    if v["type"] != kind {
        return Err(LOGIN_FAILED);
    }
    let raw = v[if device { "verificationUrl" } else { "authUrl" }]
        .as_str()
        .filter(|s| s.len() <= 8192)
        .ok_or(LOGIN_FAILED)?;
    let url = url::Url::parse(raw).map_err(|_| LOGIN_FAILED)?;
    if url.scheme() != "https"
        || !matches!(url.host_str(), Some("auth.openai.com" | "chatgpt.com"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        || url.query_pairs().any(|(k, _)| {
            matches!(
                k.as_ref(),
                "code" | "access_token" | "id_token" | "refresh_token" | "client_secret"
            )
        })
    {
        return Err(LOGIN_FAILED);
    }
    if device {
        return device_challenge(url.as_str(), v["userCode"].as_str().ok_or(LOGIN_FAILED)?);
    }
    Ok(json!({"url":url.as_str(),"method":"browser","expires_in":LIFETIME.as_secs()}))
}

// Each CLI's parser validates the exact provider URL before reaching here.
pub(super) fn device_challenge(url: &str, code: &str) -> Result<Value> {
    if !(4..=32).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(LOGIN_FAILED);
    }
    Ok(json!({"url":url,"method":"device","user_code":code,"expires_in":LIFETIME.as_secs()}))
}
struct Flow {
    owner: String,
    id: String,
    start: Instant,
    stop: Option<oneshot::Sender<()>>,
    claude: Option<claude::Prompt>,
    done: Option<Result<()>>,
}
#[derive(Default)]
pub(crate) struct Logins(Mutex<HashMap<String, Flow>>);

#[cfg(all(test, unix))]
pub(super) fn expire(accounts: &Accounts, request_id: &str) {
    let mut flows = accounts.native_logins.0.lock().unwrap();
    flows.get_mut(request_id).unwrap().start -= LIFETIME + START + Duration::from_secs(16);
}

enum Active {
    Codex(Client, String),
    Claude(claude::Login),
    Pi(pi::Device),
    Host(host_browser::Login),
}

impl Active {
    async fn finish(&mut self, db: &EvaDb, row: &Row, bin: &Path) -> Result<Identity> {
        match self {
            Self::Codex(client, login) => {
                client.finished(login).await?;
                timeout(Duration::from_secs(15), client.read()).await.unwrap_or(Err(TIMEOUT))
            }
            Self::Pi(device) => {
                device.finished().await?;
                pi::status(db, row, bin).await
            }
            Self::Claude(login) => {
                login.finish().await?;
                status::probe(db, row, bin).await
            }
            Self::Host(login) => login.finish(db, row, bin).await,
        }
    }
}

async fn launch(
    db: &EvaDb,
    row: &Row,
    bin: &Path,
    method: &str,
) -> Result<(Active, Value, Option<claude::Prompt>)> {
    if method == "claude_code" {
        let (login, url, prompt) = claude::Login::launch(db, row, bin).await?;
        return Ok((
            Active::Claude(login),
            json!({"method":method, "url":url, "expires_in":LIFETIME.as_secs()}),
            Some(prompt),
        ));
    }
    if method == "host_browser" {
        let login = host_browser::Login::launch(db, row, bin)?;
        return Ok((
            Active::Host(login),
            json!({"method":method, "expires_in":LIFETIME.as_secs()}),
            None,
        ));
    }
    let device = method == "device";
    if row.agent == "pi" {
        let (terminal, response) = pi::Device::launch(db, row, bin).await?;
        return Ok((Active::Pi(terminal), response, None));
    }
    let cmd = row.command(db, bin)?;
    let mut client = Client::start(cmd).await?;
    let result = client
        .request(
            3,
            "account/login/start",
            json!({"type":if device{"chatgptDeviceCode"}else{"chatgpt"}}),
        )
        .await?;
    let login = result["loginId"]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 256)
        .ok_or(LOGIN_FAILED)?
        .to_owned();
    match challenge(&result, device) {
        Ok(response) => Ok((Active::Codex(client, login), response, None)),
        Err(e) => {
            client.cancel(&login).await;
            Err(e)
        }
    }
}

pub(super) async fn begin(
    accounts: Arc<Accounts>,
    owner: &str,
    id: &str,
    method: &str,
) -> Result<Value> {
    if method == "host_browser" && !host_browser::has_desktop() {
        return Err(INVALID);
    }
    begin_using(accounts, owner, id, method, None).await
}

pub(super) async fn begin_using(
    accounts: Arc<Accounts>,
    owner: &str,
    id: &str,
    method: &str,
    injected: Option<PathBuf>,
) -> Result<Value> {
    let db = &accounts.db;
    let lease = Lease::claim(db, id, true)?;
    let row = lookup(db, id)?;
    let allowed = match method {
        "claude_code" => claude::eligible(&row),
        "host_browser" => host_browser::eligible(&row),
        "browser" => row.agent == "codex",
        "device" => row.agent == "codex" || (row.agent == "pi" && row.fingerprint.is_none()),
        _ => false,
    };
    if row.existing || !allowed {
        return Err(INVALID);
    }
    let bin = binary(&accounts.cfg, &row.agent, injected)?;
    let (tx, rx) = oneshot::channel();
    let request_id = Uuid::new_v4().simple().to_string();
    {
        let mut flows = accounts.native_logins.0.lock().map_err(|_| BUSY)?;
        flows.retain(|_, f| f.start.elapsed() < LIFETIME + Duration::from_secs(60));
        if flows.len() >= 8 {
            return Err(BUSY);
        }
        state(db, &row, "sign_in", None)?;
        flows.insert(
            request_id.clone(),
            Flow {
                owner: owner.to_owned(),
                id: id.to_owned(),
                start: Instant::now(),
                stop: Some(tx),
                claude: None,
                done: None,
            },
        );
    }
    let started = timeout(START, launch(db, &row, &bin, method))
        .await
        .map_err(|_| TIMEOUT)
        .and_then(|r| r);
    let (mut active, mut result, prompt) = match started {
        Ok(v) => v,
        Err(e) => {
            if let Ok(mut flows) = accounts.native_logins.0.lock() {
                flows.remove(&request_id);
            }
            if row.agent == "pi" {
                let _ = record(db, &row, Err(e));
            }
            return Err(e);
        }
    };
    if let Some(prompt) = prompt {
        let mut flows = accounts.native_logins.0.lock().map_err(|_| BUSY)?;
        let flow = flows.get_mut(&request_id).ok_or(EXPIRED)?;
        flow.start = Instant::now();
        flow.claude = Some(prompt);
    }
    result["request_id"] = json!(request_id);
    tokio::spawn(async move {
        let checked = tokio::select! {
            biased;
            _=rx=>Err(EXPIRED),
            _=tokio::time::sleep(LIFETIME)=>Err(EXPIRED),
            done=active.finish(&accounts.db, &row, &bin)=>done,
        };
        if checked.is_err() {
            if let Active::Codex(client, login) = &mut active {
                client.cancel(login).await;
            }
        }
        // Drop the login child before releasing the account, even on timeout.
        drop(active);
        if let Ok(mut flows) = accounts.native_logins.0.lock() {
            if let Some(flow) = flows.get_mut(&request_id) {
                flow.claude = None;
                if flow.stop.take().is_some() {
                    flow.done = Some(record(&accounts.db, &row, checked).map(|(row, _)| {
                        crate::local::menu::health::cleared(&accounts.db, &row.id);
                    }));
                }
            }
            drop(lease);
        }
    });
    Ok(result)
}

pub(super) fn submit_claude_code(
    accounts: &Accounts,
    owner: &str,
    request_id: &str,
    code: String,
) -> Result<Value> {
    let mut flows = accounts.native_logins.0.lock().map_err(|_| BUSY)?;
    let prompt = flows
        .get_mut(request_id)
        .filter(|f| f.owner == owner && f.start.elapsed() < LIFETIME)
        .and_then(|f| f.claude.as_mut())
        .ok_or(EXPIRED)?;
    prompt.submit(code)?;
    Ok(json!({"state":"pending"}))
}

pub(super) fn progress(
    accounts: &Accounts,
    owner: &str,
    request_id: &str,
    cancel: bool,
) -> Result<Value> {
    let mut flows = accounts.native_logins.0.lock().map_err(|_| BUSY)?;
    let flow = flows
        .get_mut(request_id)
        .filter(|f| f.owner == owner)
        .ok_or(EXPIRED)?;
    if flow.done.is_none()
        && !cancel
        && flow.start.elapsed() < LIFETIME + START + Duration::from_secs(15)
    {
        return Ok(json!({"state":"pending"}));
    }
    let Some(mut flow) = flows.remove(request_id) else {
        return Err(EXPIRED);
    };
    drop(flows);
    if let Some(result) = flow.done.take() {
        result?;
        let row = lookup(&accounts.db, &flow.id)?;
        return Ok(json!({"state":"complete","profile":row.public(&accounts.cfg,&accounts.db)?}));
    }
    if let Some(tx) = flow.stop.take() {
        let _ = tx.send(());
    }
    if cancel {
        return Ok(json!({"state":"cancelled"}));
    }
    Err(EXPIRED)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codex_rejects_other_accounts_and_untrusted_sign_in_links() {
        for value in ["apiKey", "amazonBedrock", "chatgptAuthTokens", "none"] {
            assert!(identify(&json!({"account":{"type":value,"email":"sample"}})).is_err());
        }
        assert!(
            identify(&json!({"account":{"type":"chatgpt","email":null},"userId":"subject"}))
                .is_ok()
        );
        let mut reply = json!({"type":"chatgptDeviceCode","verificationUrl":"https://auth.openai.com/codex/device","userCode":"ABCD-1234"});
        assert!(challenge(&reply, true).is_ok());
        assert!(challenge(&reply, false).is_err());
        let mut with_user = url::Url::parse("https://chatgpt.com").unwrap();
        with_user.set_username("user").unwrap();
        for v in [
            "https://example.com",
            "http://auth.openai.com",
            "https://auth.openai.com.example.com",
            "https://auth.openai.com:1234",
            with_user.as_str(),
            "https://auth.openai.com/?access_token=sample",
            "https://auth.openai.com/#fragment",
        ] {
            reply["verificationUrl"] = json!(v);
            assert!(challenge(&reply, true).is_err());
        }
        reply["verificationUrl"] = json!("https://auth.openai.com/codex/device");
        reply["userCode"] = json!("A B\nCD");
        assert!(challenge(&reply, true).is_err());
    }
}
