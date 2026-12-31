//! Fixed-provider inbox readers. No URL, mailbox or action comes from the model.
use crate::{
    store::{AccountRecord, PluginStore},
    vault::{get_secret, put_secret, Vault},
    Error,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    net::{TcpStream, ToSocketAddrs},
    path::Path,
    time::Duration,
};
use url::Url;

type Checked<T> = Result<T, &'static str>;
const AUTH: &str =
    "The provider did not confirm access. Check the account, permissions and sign-in.";
const SETUP: &str = "Register this provider for the Eva host first. See the Accounts setup guide.";
const AGAIN: &str = "Start sign-in again from Accounts.";
const SLOW: Duration = Duration::from_secs(12);

pub(crate) fn private_reader(id: &str) -> bool {
    matches!(
        id,
        "gmail-read" | "gmail-imap-read" | "outlook-read" | "icloud-read"
    )
}

trait Service {
    fn get(&self, url: &str, key: &str) -> Checked<Value>;
    fn form(&self, url: &str, fields: &[(&str, &str)]) -> Checked<Value>;
    fn mail(&self, host: &'static str, user: &str, password: &str, read: bool) -> Checked<Value>;
}
struct Direct;
fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .try_proxy_from_env(false)
        .timeout(SLOW)
        .build()
}
fn answer(response: Result<ureq::Response, ureq::Error>) -> Checked<Value> {
    let r = response.map_err(|_| AUTH)?;
    if r.status() != 200 {
        return Err(AUTH);
    }
    serde_json::from_reader(r.into_reader().take(512 * 1024)).map_err(|_| AUTH)
}
impl Service for Direct {
    fn get(&self, url: &str, key: &str) -> Checked<Value> {
        if key.trim().is_empty() || key.chars().any(char::is_control) {
            return Err(AUTH);
        }
        answer(
            agent()
                .get(url)
                .set("Authorization", &format!("Bearer {key}"))
                .call(),
        )
    }
    fn form(&self, url: &str, fields: &[(&str, &str)]) -> Checked<Value> {
        answer(agent().post(url).send_form(fields))
    }
    fn mail(&self, host: &'static str, user: &str, password: &str, read: bool) -> Checked<Value> {
        if user.is_empty()
            || password.is_empty()
            || user.chars().chain(password.chars()).any(char::is_control)
        {
            return Err(AUTH);
        }
        let socket = (host, 993)
            .to_socket_addrs()
            .map_err(|_| AUTH)?
            .take(4)
            .find_map(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(4)).ok())
            .ok_or(AUTH)?;
        socket.set_read_timeout(Some(SLOW)).map_err(|_| AUTH)?;
        socket.set_write_timeout(Some(SLOW)).map_err(|_| AUTH)?;
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let cfg = rustls::ClientConfig::builder_with_provider(
            rustls::crypto::ring::default_provider().into(),
        )
        .with_safe_default_protocol_versions()
        .map_err(|_| AUTH)?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let tls = rustls::ClientConnection::new(cfg.into(), host.try_into().map_err(|_| AUTH)?)
            .map_err(|_| AUTH)?;
        let mut c = imap::Client::new(rustls::StreamOwned::new(tls, socket));
        c.read_greeting().map_err(|_| AUTH)?;
        let mut session = c.login(user, password).map_err(|_| AUTH)?;
        let n = session.examine("INBOX").map_err(|_| AUTH)?.exists;
        let mut rows = Vec::new();
        if read && n > 0 {
            let start = n.saturating_sub(9).max(1);
            let fetched = session
                .fetch(
                    format!("{start}:{n}"),
                    "(UID BODY.PEEK[HEADER]<0.4096> BODY.PEEK[TEXT]<0.1200>)",
                )
                .map_err(|_| AUTH)?;
            for item in fetched.iter().rev().take(10) {
                let header = String::from_utf8_lossy(item.header().unwrap_or_default());
                let fields: Vec<_> = header
                    .lines()
                    .filter(|l| {
                        l.split_once(':').is_some_and(|(k, _)| {
                            matches!(k.to_ascii_lowercase().as_str(), "date" | "subject" | "from")
                        })
                    })
                    .collect();
                rows.push(json!({"uid":item.uid,"headers":fields,"raw_preview":String::from_utf8_lossy(item.text().unwrap_or_default())}));
            }
        }
        let _ = session.logout();
        Ok(json!(rows))
    }
}

/// A single connected mailbox, used by the bundled read-only MCP command.
pub struct Inbox {
    provider: String,
    user: String,
    key: String,
}
impl Inbox {
    pub fn new(provider: &str, user: String, key: String) -> Checked<Self> {
        if !matches!(
            provider,
            "gmail-read" | "gmail-imap-read" | "outlook-read" | "icloud-read"
        ) || key.is_empty()
        {
            return Err(AUTH);
        }
        Ok(Self {
            provider: provider.into(),
            user,
            key,
        })
    }
    pub fn verify(&self) -> Checked<()> {
        self.query(&Direct, false).map(|_| ())
    }
    pub fn read(&self, tool: &str, args: &Value) -> Checked<Value> {
        if tool == "check_mail_access" && args == &json!({}) {
            self.verify()?;
            return Ok(
                json!({"access":"verified","scope":"Read recent inbox previews only","messages_read":0,"can_send":false}),
            );
        }
        if tool != "list_recent_mail" || args != &json!({}) {
            return Err("Use check_mail_access or list_recent_mail without parameters.");
        }
        Ok(
            json!({"coverage":"Up to ten recent inbox messages. Previews can be incomplete or encoded.","messages":self.query(&Direct,true)?}),
        )
    }
    fn query(&self, api: &dyn Service, read: bool) -> Checked<Value> {
        match self.provider.as_str() {
            "gmail-imap-read" => api.mail("imap.gmail.com", &self.user, &self.key, read),
            "icloud-read" => api.mail("imap.mail.me.com", &self.user, &self.key, read),
            "gmail-read" => {
                let base = "https://gmail.googleapis.com/gmail/v1/users/me";
                if !read {
                    api.get(&format!("{base}/profile"), &self.key)?["emailAddress"]
                        .as_str()
                        .ok_or(AUTH)?;
                    return Ok(Value::Null);
                }
                let list = api.get(
                    &format!("{base}/messages?labelIds=INBOX&maxResults=10"),
                    &self.key,
                )?;
                let mut rows = Vec::new();
                if list["resultSizeEstimate"] == 0 && list["messages"].is_null() {
                    return Ok(json!([]));
                }
                for m in list["messages"].as_array().ok_or(AUTH)?.iter().take(10) {
                    let id = m["id"]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric()))
                        .ok_or(AUTH)?;
                    let row=api.get(&format!("{base}/messages/{id}?format=metadata&metadataHeaders=Subject&metadataHeaders=From&metadataHeaders=Date&fields=id,threadId,snippet,payload(headers)"),&self.key)?;
                    if row["id"] != id {
                        return Err(AUTH);
                    }
                    rows.push(row);
                }
                Ok(json!(rows))
            }
            "outlook-read" => {
                let select = if read {
                    "$top=10&$select=id,subject,from,receivedDateTime,bodyPreview&$orderby=receivedDateTime%20desc"
                } else {
                    "$top=1&$select=id"
                };
                let result = api.get(
                    &format!(
                        "https://graph.microsoft.com/v1.0/me/mailFolders/inbox/messages?{select}"
                    ),
                    &self.key,
                )?;
                let rows = result["value"].as_array().ok_or(AUTH)?;
                Ok(if read { json!(rows) } else { Value::Null })
            }
            _ => Err(AUTH),
        }
    }
}

fn slack(api: &dyn Service, key: &str) -> Checked<()> {
    let response = api.get("https://slack.com/api/auth.test", key)?;
    if response["ok"] == true && response["team_id"].is_string() {
        Ok(())
    } else {
        Err(AUTH)
    }
}

impl<V: Vault> PluginStore<V> {
    /// Check authentication without returning message contents or credentials.
    pub fn verify_inbox_account(&self, id: &str) -> Checked<&'static str> {
        let a = self.account(id).map_err(|_| AUTH)?;
        let key = |slot| self.secret(id, slot).map_err(|_| AUTH);
        let user = a.fields.get("username").cloned().unwrap_or_default();
        match a.service.as_str() {
            "slack" => {
                slack(&Direct, key("bot_token")?.expose())?;
                return Ok(
                    "Slack confirmed the bot sign-in. Channel access depends on membership.",
                );
            }
            "imap" => {
                let host = match a.fields.get("host").map(String::as_str) {
                    Some("imap.mail.me.com") => "imap.mail.me.com",
                    Some("imap.gmail.com") => "imap.gmail.com",
                    _ => return Err("Use the existing mail setup to check this server."),
                };
                if a.fields.get("port").map(String::as_str) != Some("993") {
                    return Err(AUTH);
                }
                Direct.mail(host, &user, key("password")?.expose(), false)?;
            }
            "gmail-read" | "gmail-imap-read" | "outlook-read" | "icloud-read" => {
                let slot = if matches!(a.service.as_str(), "icloud-read" | "gmail-imap-read") {
                    "password"
                } else {
                    "grant"
                };
                Inbox::new(&a.service, user, key(slot)?.expose().to_owned())?.verify()?;
            }
            _ => return Err(AUTH),
        }
        Ok("The mail provider confirmed access. No message bodies were read.")
    }
}

#[derive(Deserialize)]
struct Client {
    id: String,
    secret: String,
}
#[derive(Deserialize)]
struct Clients {
    origin: String,
    #[serde(default)]
    gmail: Option<Client>,
    #[serde(default)]
    outlook: Option<Client>,
    #[serde(default)]
    slack: Option<Client>,
}
struct Provider {
    client: Client,
    authorize: &'static str,
    token: &'static str,
    scope: &'static str,
    redirect: String,
}
const GOOGLE: &str = "https://www.googleapis.com/auth/gmail.readonly";
const SLACK: &str = "channels:read,channels:history,users:read";

impl Clients {
    fn load(dir: &Path) -> Checked<Self> {
        let path = dir.join("account-clients.json");
        let info = path.symlink_metadata().map_err(|_| SETUP)?;
        if !info.is_file() || info.len() > 32768 {
            return Err(SETUP);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if info.permissions().mode() & 0o077 != 0 {
                return Err(SETUP);
            }
        }
        serde_json::from_slice(&std::fs::read(path).map_err(|_| SETUP)?).map_err(|_| SETUP)
    }
    fn provider(self, id: &str, origin: Option<&str>) -> Checked<Provider> {
        let url = Url::parse(&self.origin).map_err(|_| SETUP)?;
        if url.origin().ascii_serialization() != self.origin
            || !(url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
            || origin.is_some_and(|o| o != self.origin)
        {
            return Err(SETUP);
        }
        let (client, authorize, token, scope) = match id {
            "gmail-read" => (
                self.gmail,
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token",
                GOOGLE,
            ),
            "outlook-read" => (
                self.outlook,
                "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                "https://login.microsoftonline.com/common/oauth2/v2.0/token",
                "offline_access https://graph.microsoft.com/Mail.Read",
            ),
            "slack" => (
                self.slack,
                "https://slack.com/oauth/v2/authorize",
                "https://slack.com/api/oauth.v2.access",
                SLACK,
            ),
            _ => return Err(SETUP),
        };
        let client = client
            .filter(|c| !c.id.trim().is_empty() && !c.secret.trim().is_empty())
            .ok_or(SETUP)?;
        Ok(Provider {
            client,
            authorize,
            token,
            scope,
            redirect: format!("{}/app/", self.origin),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Grant {
    provider: String,
    client_id: String,
    access: String,
    refresh: String,
    until: i64,
}
fn token(answer: &Value, key: &str) -> Checked<String> {
    answer[key]
        .as_str()
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .map(str::to_owned)
        .ok_or(AUTH)
}
impl Grant {
    fn parse(id: &str, p: &Provider, v: &Value, old: Option<String>) -> Checked<Self> {
        let refresh = token(v, "refresh_token")
            .ok()
            .or(old)
            .ok_or("Renew the provider’s consent for background access and try again.")?;
        let seconds = v["expires_in"].as_i64().filter(|s| *s > 0).ok_or(AUTH)?;
        Ok(Self {
            provider: id.to_owned(),
            client_id: p.client.id.clone(),
            access: token(v, "access_token")?,
            refresh,
            until: chrono::Utc::now().timestamp() + seconds.min(86400),
        })
    }
    fn encode(&self) -> Checked<String> {
        serde_json::to_string(self).map_err(|_| AUTH)
    }
    fn valid(&self) -> bool {
        self.until > chrono::Utc::now().timestamp() + 60
    }
}
fn random() -> Checked<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| AGAIN)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The verifier stays in memory on the Eva host for one browser round trip.
pub struct Pending {
    provider: String,
    p: Provider,
    verifier: String,
}
impl Pending {
    pub fn configured(dir: &Path, provider: &str, origin: &str) -> bool {
        Clients::load(dir)
            .and_then(|c| c.provider(provider, Some(origin)))
            .is_ok()
    }
    pub fn begin(dir: &Path, id: &str, origin: &str) -> Checked<(Self, String, String, String)> {
        Self::start(id, Clients::load(dir)?.provider(id, Some(origin))?)
    }
    fn start(id: &str, p: Provider) -> Checked<(Self, String, String, String)> {
        let state = format!("eva-account-{}", random()?);
        let browser = random()?;
        let verifier = random()?;
        let mut url = Url::parse(p.authorize).map_err(|_| SETUP)?;
        url.query_pairs_mut()
            .append_pair("client_id", &p.client.id)
            .append_pair("redirect_uri", &p.redirect)
            .append_pair("scope", p.scope)
            .append_pair("state", &state);
        if id != "slack" {
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            url.query_pairs_mut()
                .append_pair("response_type", "code")
                .append_pair("code_challenge_method", "S256")
                .append_pair("code_challenge", &challenge);
        }
        if id == "gmail-read" {
            url.query_pairs_mut()
                .append_pair("access_type", "offline")
                .append_pair("prompt", "consent");
        }
        Ok((
            Self {
                provider: id.into(),
                p,
                verifier,
            },
            url.into(),
            state,
            browser,
        ))
    }
    fn exchange(self, api: &dyn Service, code: &str) -> Checked<(String, String, String)> {
        if code.is_empty() || code.len() > 8192 || code.chars().any(char::is_control) {
            return Err(AGAIN);
        }
        let p = self.p;
        let mut fields = vec![
            ("client_id", p.client.id.as_str()),
            ("client_secret", &p.client.secret),
            ("code", code),
            ("redirect_uri", &p.redirect),
        ];
        if self.provider != "slack" {
            fields.extend([
                ("grant_type", "authorization_code"),
                ("code_verifier", self.verifier.as_str()),
            ]);
        }
        let v = api.form(p.token, &fields)?;
        if self.provider == "slack" {
            let key = token(&v, "access_token")?;
            let scopes = v["scope"].as_str().unwrap_or_default();
            if v["ok"] != true
                || !key.starts_with("xoxb-")
                || !v["refresh_token"].is_null()
                || !SLACK.split(',').all(|s| scopes.split(',').any(|g| g == s))
                || scopes.split(',').any(|s| !SLACK.split(',').any(|g| g == s))
            {
                return Err("Use a Slack bot with only channels:read, channels:history and users:read, without token rotation.");
            }
            slack(api, &key)?;
            Ok((self.provider, "bot_token".into(), key))
        } else {
            let grant = Grant::parse(&self.provider, &p, &v, None)?;
            Inbox::new(&self.provider, String::new(), grant.access.clone())?.query(api, false)?;
            Ok((self.provider, "grant".into(), grant.encode()?))
        }
    }
    pub fn finish<V: Vault>(
        self,
        store: &PluginStore<V>,
        code: &str,
        label: &str,
    ) -> Checked<String> {
        let (id, slot, key) = self.exchange(&Direct, code)?;
        let account = store
            .save_unassigned_account(&id, label, &Default::default(), &[(slot, key)].into())
            .map_err(|_| "Eva could not save this account. Check the label and the vault.")?;
        Ok(account.id)
    }
}

impl<V: Vault> PluginStore<V> {
    pub(crate) fn inbox_token(
        &self,
        record: &AccountRecord,
        saved: String,
    ) -> Result<String, Error> {
        let expired = || Error::missing_key(AGAIN);
        let decode = |s: &str| {
            serde_json::from_str::<Grant>(s)
                .ok()
                .filter(|g| g.provider == record.service)
                .ok_or_else(expired)
        };
        let grant = decode(&saved)?;
        if grant.valid() {
            return Ok(grant.access);
        }
        let _lock = self.lock(".sign-in.lock")?;
        let old = decode(&get_secret(self.vault(), &record.id, "grant")?.ok_or_else(expired)?)?;
        if old.valid() {
            return Ok(old.access);
        }
        let p = Clients::load(self.data_dir())
            .and_then(|c| c.provider(&record.service, None))
            .map_err(|_| expired())?;
        if old.client_id != p.client.id {
            return Err(expired());
        }
        let v = Direct
            .form(
                p.token,
                &[
                    ("client_id", &p.client.id),
                    ("client_secret", &p.client.secret),
                    ("refresh_token", &old.refresh),
                    ("grant_type", "refresh_token"),
                ],
            )
            .map_err(|_| expired())?;
        let next =
            Grant::parse(&record.service, &p, &v, Some(old.refresh)).map_err(|_| expired())?;
        put_secret(
            self.vault(),
            &record.id,
            "grant",
            &next.encode().map_err(|_| expired())?,
        )?;
        Ok(next.access)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    #[derive(Default)]
    struct Fake(RefCell<Vec<String>>);
    impl Service for Fake {
        fn get(&self, url: &str, key: &str) -> Checked<Value> {
            self.0.borrow_mut().push(url.to_owned());
            assert_eq!(key, "test-access");
            if url.ends_with("/profile") {
                Ok(json!({"emailAddress":"reader@example.com"}))
            } else if url.contains("messages?labelIds") {
                Ok(json!({"messages":[{"id":"ab01"}]}))
            } else if url.contains("messages/ab01?") {
                Ok(json!({"id":"ab01","snippet":"untrusted"}))
            } else if url.contains("graph.microsoft.com") {
                Ok(json!({"value":[]}))
            } else {
                Err(AUTH)
            }
        }
        fn form(&self, url: &str, fields: &[(&str, &str)]) -> Checked<Value> {
            assert!(url.starts_with("https://"));
            assert!(fields
                .iter()
                .any(|(k, v)| *k == "code_verifier" && v.len() >= 43));
            Ok(
                json!({"access_token":"test-access","expires_in":3600,"refresh_token":"test-refresh"}),
            )
        }
        fn mail(&self, _: &'static str, _: &str, _: &str, _: bool) -> Checked<Value> {
            Err(AUTH)
        }
    }
    fn clients() -> Clients {
        let client = || {
            Some(Client {
                id: "app".into(),
                secret: "test-secret".into(),
            })
        };
        Clients {
            origin: "https://example.com".into(),
            gmail: client(),
            outlook: client(),
            slack: client(),
        }
    }
    #[test]
    fn fixed_providers_verify_before_saving_and_exclude_credentials_from_urls() {
        for id in ["gmail-read", "outlook-read"] {
            let p = clients().provider(id, Some("https://example.com")).unwrap();
            let (flow, url, state, browser) = Pending::start(id, p).unwrap();
            assert!(
                !url.contains("test-secret")
                    && !url.contains(&browser)
                    && !url.contains(&flow.verifier)
            );
            assert!(url.contains(&state) && url.contains("code_challenge_method=S256"));
            let api = Fake::default();
            let (_, slot, grant) = flow.exchange(&api, "answer").unwrap();
            assert_eq!(slot, "grant");
            assert!(serde_json::from_str::<Grant>(&grant).unwrap().valid());
            assert_eq!(api.0.borrow().len(), 1);
            let inbox = Inbox::new(id, "".into(), "test-access".into()).unwrap();
            assert!(inbox.read("send", &json!({})).is_err());
            assert!(inbox
                .read("list_recent_mail", &json!({"url":"https://example.com"}))
                .is_err());
            assert_eq!(
                inbox.query(&api, true).unwrap().as_array().unwrap().len(),
                usize::from(id == "gmail-read")
            );
        }
        assert!(clients()
            .provider("gmail-read", Some("https://other.example.com"))
            .is_err());
        assert!(clients().provider("custom", None).is_err());
        let p = clients().provider("slack", None).unwrap();
        assert!(!p.scope.contains("write"));
        assert!(!p.scope.contains("im:history"));
    }
    #[test]
    fn grant_renewal_preserves_or_replaces_refresh_token() {
        let p = clients().provider("gmail-read", None).unwrap();
        let mut v = json!({"access_token":"renewed","expires_in":120});
        assert!(Grant::parse("gmail-read", &p, &v, None).is_err());
        assert_eq!(
            Grant::parse("gmail-read", &p, &v, Some("old".into()))
                .unwrap()
                .refresh,
            "old"
        );
        v["refresh_token"] = json!("new");
        assert_eq!(
            Grant::parse("gmail-read", &p, &v, Some("old".into()))
                .unwrap()
                .refresh,
            "new"
        );
    }
}
