//! Independent Cloudflare Access grants for browser sign-in, Chat assistants
//! and Work. Verify the signed assertion on each request. Only public keys are cached.
use crate::config::EvaConfig;
use axum::{extract::ConnectInfo, http::HeaderMap, Extension};
use eva_worklevel::WorkLevel;
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owner {
    pub host: String,
    pub team: String,
    pub audience: String,
    pub email: String,
    #[serde(default)]
    pub preselect: bool,
}

#[derive(Deserialize)]
struct Identity {
    email: String,
    sub: String,
    exp: u64,
    #[serde(rename = "type")]
    kind: String,
}

fn single<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut values = headers.get_all(key).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

impl Owner {
    fn accepts(&self, cfg: &EvaConfig, headers: &HeaderMap, write: bool) -> bool {
        self.browser(headers, write)
            && (single(headers, "authorization").is_some_and(|s| s.starts_with("Bearer ") && s.len() > 7)
                || self.browser_grant(cfg, headers))
            && !headers
                .get_all("sec-ch-ua-mobile")
                .iter()
                .any(|v| v != "?0")
            && single(headers, "user-agent").is_some_and(|ua| {
                let ua = ua.to_ascii_lowercase();
                !["android", "iphone", "ipad", "ipod", "mobile"]
                    .iter()
                    .any(|s| ua.contains(s))
            })
    }

    fn browser(&self, headers: &HeaderMap, write: bool) -> bool {
        let label = |s: &str| {
            !s.is_empty()
                && s.len() <= 63
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        };
        let origin = format!("https://{}", self.host);
        label(&self.team)
            && self.host.contains('.')
            && self.host.split('.').all(label)
            && !self.audience.is_empty()
            && self.email.contains('@')
            && single(headers, "host") == Some(self.host.as_str())
            && (if write || headers.contains_key("origin") {
                single(headers, "origin") == Some(origin.as_str())
            } else {
                single(headers, "sec-fetch-site") == Some("same-origin")
            })
            && single(headers, "cf-access-authenticated-user-email")
                .is_some_and(|s| s.eq_ignore_ascii_case(&self.email))
            && (!headers.contains_key("sec-fetch-site")
                || single(headers, "sec-fetch-site") == Some("same-origin"))
            && crate::approvals_exec::client_via(headers) == "dashboard"
            && single(headers, "cf-access-jwt-assertion").is_some()
    }

    // A browser grant never extends another grant to a different person,
    // app or hostname. Require Fetch Metadata and a non-simple request header
    // even on reads. An explicit Authorization header always takes precedence.
    fn browser_grant(&self, cfg: &EvaConfig, headers: &HeaderMap) -> bool {
        let Some(grant) = &cfg.server.browser_access else { return false };
        self.host == grant.host && self.team == grant.team && self.audience == grant.audience
            && self.email.eq_ignore_ascii_case(&grant.email)
            && !headers.contains_key("authorization")
            && !headers.contains_key("upgrade")
            && single(headers, "x-eva-browser") == Some("1")
            && single(headers, "sec-fetch-site") == Some("same-origin")
            && crate::check_cf_access(cfg, headers).is_ok()
    }

    fn confirms(&self, issuer: &str, jwt: &str, keys: &JwkSet) -> Option<()> {
        let header = decode_header(jwt).ok()?;
        if header.alg != Algorithm::RS256 {
            return None;
        }
        let key = DecodingKey::from_jwk(keys.find(&header.kid?)?).ok()?;
        let mut policy = Validation::new(Algorithm::RS256);
        policy.set_issuer(&[issuer]);
        policy.set_audience(&[&self.audience]);
        policy.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        policy.validate_nbf = true;
        policy.leeway = 0;
        let id = decode::<Identity>(jwt, &key, &policy).ok()?.claims;
        (id.kind == "app" && !id.sub.trim().is_empty()
            && id.exp > jsonwebtoken::get_current_timestamp()
            && id.email.eq_ignore_ascii_case(&self.email)).then_some(())
    }
}

trait PublicKeys {
    fn load(&self, issuer: &str) -> Option<JwkSet>;
}
struct Access;
#[cfg(not(test))]
impl PublicKeys for Access {
    fn load(&self, issuer: &str) -> Option<JwkSet> {
        use std::io::Read;
        let response = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(Duration::from_secs(4))
            .build()
            .get(&format!("{issuer}/cdn-cgi/access/certs"))
            .call()
            .ok()?;
        if response.status() != 200 {
            return None;
        }
        serde_json::from_reader(response.into_reader().take(128 * 1024)).ok()
    }
}

// Limit refreshes even on an unavailable endpoint. Never reuse stale keys after expiry.
struct Cache {
    issuer: String,
    fetched: Instant,
    keys: Option<Arc<JwkSet>>,
}
impl Cache {
    fn fresh(&self, issuer: &str) -> bool {
        let ttl = if self.keys.is_some() { 300 } else { 15 };
        self.issuer == issuer && self.fetched.elapsed() < Duration::from_secs(ttl)
    }
}

async fn public_keys(
    slot: &tokio::sync::Mutex<Option<Cache>>,
    issuer: &str,
    source: impl PublicKeys + Send + 'static,
) -> Option<Arc<JwkSet>> {
    let mut slot = slot.lock().await;
    if let Some(old) = slot.as_ref().filter(|c| c.fresh(issuer)) {
        return old.keys.clone();
    }
    let target = issuer.to_owned();
    let keys = tokio::task::spawn_blocking(move || source.load(&target))
        .await
        .ok()?
        .map(Arc::new);
    *slot = Some(Cache {
        issuer: issuer.to_owned(),
        fetched: Instant::now(),
        keys: keys.clone(),
    });
    keys
}

/// The Access cookie is handled at the edge. Only accept its signed application
/// assertion through a local tunnel. Never trust a forwarded peer address.
pub(crate) async fn browser_session(
    st: &crate::AppState,
    peer: Option<SocketAddr>,
    headers: &HeaderMap,
    write: bool,
) -> bool {
    let Some(owner) = &st.cfg.server.browser_access else { return false };
    crate::normalize_bearer(st.api_bearer.as_deref()).is_some()
        && peer.is_some_and(|p| p.ip().to_canonical().is_loopback())
        && owner.browser_grant(&st.cfg, headers)
        && owner.browser(headers, write)
        && signed(owner, headers).await
}

pub(crate) async fn verified(
    cfg: &EvaConfig,
    level: WorkLevel,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: &HeaderMap,
    write: bool,
) -> bool {
    let Some(owner) = cfg.server.work_access.as_ref() else {
        return false;
    };
    if level != WorkLevel::Turbo
        || !peer.is_some_and(|p| p.0 .0.ip().is_loopback())
        || !owner.accepts(cfg, headers, write)
    {
        return false;
    }
    signed(owner, headers).await
}

/// This does not grant Native Work, desktop access or permission to turn off approvals.
/// Require Eva's own token to be configured even on loopback.
pub(crate) async fn chat_owner(
    st: &crate::AppState,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: &HeaderMap,
    write: bool,
) -> bool {
    let Some(owner) = st.cfg.server.chat_access.as_ref() else { return false };
    crate::normalize_bearer(st.api_bearer.as_deref()).is_some()
        && (crate::check_bearer(st.api_bearer.as_deref(), headers).is_ok()
            || owner.browser_grant(&st.cfg, headers))
        && peer.is_some_and(|p| p.0 .0.ip().is_loopback())
        && single(headers, "x-eva-agent") == Some("active")
        && owner.browser(headers, write)
        && signed(owner, headers).await
}

async fn signed(owner: &Owner, headers: &HeaderMap) -> bool {
    let issuer = format!("https://{}.cloudflareaccess.com", owner.team);
    static KEYS: OnceLock<tokio::sync::Mutex<Option<Cache>>> = OnceLock::new();
    let slot = KEYS.get_or_init(|| tokio::sync::Mutex::new(None));
    public_keys(slot, &issuer, Access)
        .await
        .and_then(|k| owner.confirms(&issuer, single(headers, "cf-access-jwt-assertion")?, &k))
        .is_some()
}

#[cfg(test)]
#[path = "../../eva-signin-openai/tests/provider/mod.rs"]
mod provider;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Use the existing test provider's made-up key. Tests never contact Access.
    impl PublicKeys for Access {
        fn load(&self, issuer: &str) -> Option<JwkSet> {
            (issuer == "https://demo.cloudflareaccess.com").then(|| {
                serde_json::from_value(json!({"keys":[provider::jwk("demo", provider::KEY_DER)]}))
                    .unwrap()
            })
        }
    }

    fn demo() -> (Owner, HeaderMap) {
        let owner = Owner {
            host: "hub.example.com".into(),
            team: "demo".into(),
            audience: "demo-app".into(),
            email: "owner@example.com".into(),
            preselect: false,
        };
        let mut h = HeaderMap::new();
        for (k, v) in [
            ("host", "hub.example.com"),
            ("origin", "https://hub.example.com"),
            ("cf-access-authenticated-user-email", "owner@example.com"),
            ("cf-access-jwt-assertion", "invalid"),
            ("user-agent", "Mozilla/5.0"),
            ("authorization", "Bearer demo"),
            ("sec-fetch-site", "same-origin"),
        ] {
            h.insert(k, v.parse().unwrap());
        }
        (owner, h)
    }

    fn assertion(overrides: serde_json::Value) -> String {
        let mut claims = json!({
            "iss":"https://demo.cloudflareaccess.com", "aud":["demo-app"], "sub":"demo",
            "type":"app", "email":"owner@example.com", "exp":chrono::Utc::now().timestamp()+300,
        });
        for (key, value) in overrides.as_object().unwrap() {
            claims[key] = value.clone();
        }
        provider::sign_rs256(&json!({"alg":"RS256","kid":"demo"}), &claims, provider::KEY_DER)
    }

    fn browser() -> (Owner, HeaderMap) {
        let (owner, mut h) = demo();
        h.remove("authorization");
        h.insert("x-eva-browser", "1".parse().unwrap());
        h.insert("cf-access-jwt-assertion", assertion(json!({})).parse().unwrap());
        (owner, h)
    }

    #[tokio::test]
    async fn browser_access_requires_an_explicit_grant_and_a_verified_same_origin_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut st = crate::asking_off::tests::state(dir.path(), None);
        let (owner, mut h) = browser();
        let peer = Some("127.0.0.1:4310".parse().unwrap());
        let cfg = Arc::make_mut(&mut st.cfg);
        cfg.server.work_access = Some(owner.clone());
        cfg.server.chat_access = Some(owner.clone());
        assert!(!browser_session(&st, peer, &h, true).await);
        Arc::make_mut(&mut st.cfg).server.browser_access = Some(owner);
        assert!(browser_session(&st, peer, &h, true).await);
        assert!(!browser_session(&st, None, &h, true).await);
        assert!(!browser_session(&st, Some("192.0.2.10:4310".parse().unwrap()), &h, true).await);
        for key in ["origin","host","x-eva-browser","sec-fetch-site","cf-access-authenticated-user-email","cf-access-jwt-assertion"] {
            let mut changed = h.clone();
            changed.append(key, h[key].clone());
            assert!(!browser_session(&st, peer, &changed, true).await, "{key}");
            changed.remove(key);
            assert!(!browser_session(&st, peer, &changed, true).await, "{key}");
        }
        for (key, value) in [
            ("host","other.example.com"), ("origin","http://hub.example.com"),
            ("origin","https://other.example.com"), ("sec-fetch-site","cross-site"),
            ("cf-access-authenticated-user-email","other@example.com"),
            ("cf-access-jwt-assertion","invalid"), ("authorization","Bearer wrong"),
            ("upgrade","websocket"), ("x-eva-browser","0"),
        ] {
            let mut changed = h.clone();
            changed.insert(key, value.parse().unwrap());
            assert!(!browser_session(&st, peer, &changed, false).await, "{key}");
        }
        for bad in [
            json!({"aud":["another-app"]}), json!({"iss":"https://other.cloudflareaccess.com"}),
            json!({"email":"other@example.com"}), json!({"sub":""}), json!({"exp":1}),
            json!({"type":"org"}), json!({"nbf":chrono::Utc::now().timestamp()+300}),
        ] {
            let mut changed = h.clone();
            changed.insert("cf-access-jwt-assertion", assertion(bad).parse().unwrap());
            assert!(!browser_session(&st, peer, &changed, false).await);
        }
        h.remove("origin");
        assert!(browser_session(&st, peer, &h, false).await);
        Arc::make_mut(&mut st.cfg).server.cf_access_allowed_emails.push("other@example.com".into());
        assert!(!browser_session(&st, peer, &h, false).await);
        Arc::make_mut(&mut st.cfg).server.cf_access_allowed_emails.clear();
        st.api_bearer = None;
        assert!(!browser_session(&st, peer, &h, false).await);
    }

    #[tokio::test]
    async fn verified_browser_uses_the_dashboard_without_receiving_a_token_or_pairing_code() {
        let dir = tempfile::tempdir().unwrap();
        let mut st = crate::asking_off::tests::state(dir.path(), None);
        let (owner, h) = browser();
        Arc::make_mut(&mut st.cfg).server.browser_access = Some(owner);
        let base = crate::asking_off::tests::serve(&st).await;
        tokio::task::spawn_blocking(move || {
            let ask = |method: &str, path: &str, headers: &HeaderMap| {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                for (key, value) in headers {
                    req = req.set(key.as_str(), value.to_str().unwrap());
                }
                let response = match req.call() {
                    Ok(r) | Err(ureq::Error::Status(_, r)) => r,
                    Err(_) => panic!("test server unavailable"),
                };
                let status = response.status();
                if status == 200 {
                    assert_eq!(response.header("cache-control"), Some("private, no-store"));
                }
                let body = response.into_string().unwrap();
                assert!(!body.contains("test-bearer-value"));
                assert!(!body.contains("owner@example.com"));
                (status, serde_json::from_str::<serde_json::Value>(&body).unwrap())
            };
            let (status, health) = ask("GET", "/api/health", &h);
            assert_eq!(status, 200);
            assert_eq!(health["browser_session"], true);
            assert_eq!(health["bearer_auth_enforced"], true);
            assert_eq!(ask("GET", "/api/approvals", &h).0, 200);
            assert_eq!(ask("POST", "/api/local/phone/pair", &h).0, 403);
            let mut invalid = h.clone();
            invalid.remove("cf-access-jwt-assertion");
            assert!(ask("GET", "/api/health", &invalid).1.get("browser_session").is_none());
            assert_eq!(ask("GET", "/api/approvals", &invalid).0, 401);
            let mut invalid = h.clone();
            invalid.remove("origin");
            assert_eq!(ask("POST", "/api/local/phone/pair", &invalid).0, 401);
        }).await.unwrap();
    }

    #[test]
    fn hub_needs_one_desktop_origin_and_the_configured_identity() {
        let (owner, h) = demo();
        let cfg = EvaConfig::default();
        assert!(owner.accepts(&cfg, &h, true));
        for key in [
            "host",
            "origin",
            "cf-access-authenticated-user-email",
            "cf-access-jwt-assertion",
            "authorization",
        ] {
            let mut changed = h.clone();
            changed.append(key, h[key].clone());
            assert!(!owner.accepts(&cfg, &changed, true), "{key}");
            changed.remove(key);
            assert!(!owner.accepts(&cfg, &changed, true), "{key}");
        }
        for (key, value) in [
            ("origin", "https://else.example.com"),
            ("host", "else.example.com"),
            ("cf-access-authenticated-user-email", "other@example.com"),
            ("user-agent", "Mozilla/5.0 Mobile"),
            ("x-eva-client", "telegram"),
            ("sec-fetch-site", "cross-site"),
        ] {
            let mut changed = h.clone();
            changed.insert(key, value.parse().unwrap());
            assert!(!owner.accepts(&cfg, &changed, true), "{key}");
        }
        let mut read = h;
        read.remove("origin");
        assert!(owner.accepts(&cfg, &read, false));
        assert!(owner
            .confirms("https://example.com", "invalid", &JwkSet { keys: vec![] })
            .is_none());
    }

    #[tokio::test]
    async fn a_bearer_and_forwarded_email_never_replace_a_verified_access_token() {
        let (owner, h) = demo();
        let mut cfg = EvaConfig::default();
        let peer = Some(Extension(ConnectInfo("127.0.0.1:4310".parse().unwrap())));
        assert!(!verified(&cfg, WorkLevel::Turbo, peer.clone(), &h, true).await);
        cfg.server.work_access = Some(owner);
        assert!(!verified(&cfg, WorkLevel::Balanced, peer, &h, true).await);
        assert!(!verified(&cfg, WorkLevel::Turbo, None, &h, true).await);
        let remote = Some(Extension(ConnectInfo("192.0.2.10:4310".parse().unwrap())));
        assert!(!verified(&cfg, WorkLevel::Turbo, remote, &h, true).await);
    }

    #[tokio::test]
    async fn hosted_full_chat_requires_both_grants_and_a_separate_chat_confirmation() {
        use crate::asking_off::{api_start, Scope};
        use axum::{extract::State, Json};
        let dir = tempfile::tempdir().unwrap();
        let mut st = crate::asking_off::tests::state(dir.path(), None);
        let (owner, mut h) = browser();
        let peer = Some(Extension(ConnectInfo("127.0.0.1:4310".parse().unwrap())));
        h.insert("x-eva-agent", "active".parse().unwrap());
        eva_worklevel::set(dir.path(), WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
        let thread = st.db.create_thread("eva", "Research").unwrap();
        let scope = Scope::chat("eva", &thread.id);
        let cfg = Arc::make_mut(&mut st.cfg);
        cfg.server.browser_access = Some(owner.clone());
        cfg.server.chat_access = Some(owner.clone());
        let start = |app, headers, understood:bool| api_start(State(app), peer.clone(), headers, Json(
            serde_json::from_value(json!({"dot_id":"eva","thread_id":thread.id,"understood":understood,
                "in_my_name":false,"deletes":false})).unwrap()));
        assert_eq!(start(st.clone(), h.clone(), true).await.status(), 403);
        Arc::make_mut(&mut st.cfg).server.work_access = Some(owner);
        assert_eq!(start(st.clone(), h.clone(), true).await.status(), 403);
        Arc::make_mut(&mut st.cfg).server.hosted_chat_permissions = true;
        let mut mobile = h.clone();
        mobile.insert("sec-ch-ua-mobile", "?1".parse().unwrap());
        assert_eq!(start(st.clone(), mobile, true).await.status(), 403);
        assert_eq!(start(st.clone(), h.clone(), false).await.status(), 400);
        let mut db = st.db.clone();
        db.hub_chat = true;
        db.hosted_mode_owner = crate::asking_off::verified_mode_owner(&st,peer.clone(),&h,true).await;
        st.db.stop_asking(&scope,"local-owner",Default::default()).unwrap();
        assert!(db.chat_goes_on("eva",&thread.id).is_none());
        assert_eq!(start(st.clone(), h.clone(), true).await.status(), 200);
        assert!(db.chat_goes_on("eva",&thread.id).is_some());
        assert!(db.chat_goes_on("eva","other").is_none());
        assert!(!st.db.asking_is_off(&scope));
        eva_worklevel::set(dir.path(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        assert!(db.chat_goes_on("eva",&thread.id).is_none());
        assert!(st.db.ask_again(&scope));
    }

    #[tokio::test]
    async fn phone_assistant_access_needs_its_own_grant_and_never_grants_work() {
        let dir = tempfile::tempdir().unwrap();
        let mut st = crate::asking_off::tests::state(dir.path(), None);
        let (owner, mut h) = demo();
        let peer = Some(Extension(ConnectInfo("127.0.0.1:4310".parse().unwrap())));
        h.insert("user-agent", "Mozilla/5.0 Mobile".parse().unwrap());
        h.insert("sec-ch-ua-mobile", "?1".parse().unwrap());
        h.insert("x-eva-agent", "active".parse().unwrap());
        let token = provider::sign_rs256(
            &json!({"alg":"RS256","kid":"demo"}),
            &json!({"iss":"https://demo.cloudflareaccess.com","aud":["demo-app"],"sub":"demo",
            "type":"app","email":"owner@example.com","exp":chrono::Utc::now().timestamp()+300}),
            provider::KEY_DER,
        );
        h.insert("cf-access-jwt-assertion", token.parse().unwrap());
        st.api_bearer = Some("demo".into());
        Arc::make_mut(&mut st.cfg).server.work_access = Some(owner.clone());
        assert!(!chat_owner(&st, peer.clone(), &h, true).await);
        Arc::make_mut(&mut st.cfg).server.chat_access = Some(owner);
        assert!(chat_owner(&st, peer.clone(), &h, true).await);
        assert!(!verified(&st.cfg, WorkLevel::Turbo, peer.clone(), &h, true).await);
        assert!(!crate::agent_spaces::same_desktop(peer.clone(), &h));
        assert!(!chat_owner(&st, None, &h, true).await);
        for key in ["origin", "host", "authorization", "x-eva-agent", "cf-access-jwt-assertion",
            "cf-access-authenticated-user-email"] {
            let mut changed = h.clone();
            changed.insert(key, "invalid".parse().unwrap());
            assert!(!chat_owner(&st, peer.clone(), &changed, true).await);
        }
        h.remove("origin");
        assert!(chat_owner(&st, peer.clone(), &h, false).await);
        assert!(!chat_owner(&st, peer.clone(), &h, true).await);
        st.api_bearer = None;
        assert!(!chat_owner(&st, peer, &h, false).await);
    }

    #[tokio::test]
    async fn a_verified_phone_can_add_only_the_skill_and_targets_on_a_saved_chat_card() {
        use crate::market;
        use axum::{extract::State, Json};
        let dir = tempfile::tempdir().unwrap();
        let mut st = crate::asking_off::tests::state(dir.path(), None);
        let (owner, mut h) = browser();
        let cfg = Arc::make_mut(&mut st.cfg);
        cfg.server.browser_access = Some(owner.clone());
        cfg.server.chat_access = Some(owner);
        h.insert("user-agent", "Mozilla/5.0 Mobile".parse().unwrap());
        h.insert("sec-ch-ua-mobile", "?1".parse().unwrap());
        h.insert("x-eva-agent", "active".parse().unwrap());
        let peer = Some(Extension(ConnectInfo("127.0.0.1:4310".parse().unwrap())));
        let db = &st.db;
        let folder = dir.path().canonicalize().unwrap();
        db.open_conn().unwrap().execute(
            "INSERT INTO projects(id,name,folder,created_at) VALUES ('p1','demo-repo',?1,'')",
            [folder.to_str().unwrap()]).unwrap();
        let thread = db.create_thread_in_project("eva", "Demo", Some("p1")).unwrap();
        let item = market::find::written(db, "trim-video", "Use to cut a clip.", "Check the length.").unwrap().shown;
        let other = market::find::written(db, "other-video", "Use to cut a clip.", "Read the clip.").unwrap().shown;
        let notice = crate::db::MessageNotice::card(crate::find_skill::NOTICE, "Check this.", json!({
            "query":"video", "items":[item], "project":{"id":"p1","name":"demo-repo"}
        }));
        let message = db.append_message_with_notices("eva", &thread.id, "assistant", "demo", "Review", &[notice]).unwrap();
        h.insert("x-eva-skill-card", message.id.to_string().parse().unwrap());
        let post = |headers:HeaderMap, body| market::act(State(st.clone()), peer, headers,
            Ok(Json(serde_json::from_value(body).unwrap())));
        let id = &item["id"];
        let add = json!({"op":"add","id":id,"to":{"agent":"eva"}});
        for key in ["origin","x-eva-agent","cf-access-jwt-assertion","x-eva-skill-card"] {
            let mut missing = h.clone();
            missing.remove(key);
            assert_eq!(post(missing, add.clone()).await.status(), 403, "{key}");
        }
        assert_eq!(post(h.clone(), json!({"op":"health"})).await.status(), 403);
        for bad in [
            json!({"op":"find","query":"unrelated"}),
            json!({"op":"found","id":other["id"]}),
            json!({"op":"holders","ids":[other["id"]]}),
            json!({"op":"add","id":other["id"],"to":{"agent":"eva"}}),
            json!({"op":"add","id":id,"to":{"agent":"scout"}}),
            json!({"op":"add","id":id,"to":{"project":"p2"}}),
        ] {
            assert_eq!(post(h.clone(), bad).await.status(), 400);
        }
        assert!(market::installed_for_test(db).is_empty());
        assert_eq!(post(h.clone(), json!({"op":"found","id":id})).await.status(), 200);
        assert_eq!(post(h.clone(), add.clone()).await.status(), 200);
        assert_eq!(post(h.clone(), json!({"op":"holders","ids":[id]})).await.status(), 200);
        assert_eq!(post(h.clone(), json!({"op":"take","id":id,"to":{"agent":"eva"}})).await.status(), 200);
        let project = json!({"op":"add","id":id,"to":{"project":"p1"}});
        assert_eq!(post(h.clone(), project.clone()).await.status(), 200);
        let held = post(h.clone(), json!({"op":"holders","ids":[id]})).await;
        let bytes = axum::body::to_bytes(held.into_body(), 4096).await.unwrap();
        let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(data["items"][id.as_str().unwrap()]["to"], json!(["project:p1"]));
        for change in ["shown=0","shown=1,sandbox_enabled=1"] {
            db.open_conn().unwrap().execute(&format!("UPDATE projects SET {change} WHERE id='p1'"), []).unwrap();
            assert_eq!(post(h.clone(), project.clone()).await.status(), 400);
        }
        crate::projects::set_thread_project(db, &thread.id, None).unwrap();
        assert_eq!(post(h, add).await.status(), 400);
    }

    #[tokio::test]
    async fn only_a_verified_chat_or_work_owner_can_review_hosted_suggestions() {
        use crate::agent_spaces::suggestions::{handle, Pending, Request};
        use axum::{extract::{Path, State}, Json};
        let dir = tempfile::tempdir().unwrap();
        let mut st = crate::asking_off::tests::state(dir.path(), Some("owner@example.com"));
        let (owner, mut h) = browser();
        let peer = Some(Extension(ConnectInfo("127.0.0.1:4310".parse().unwrap())));
        h.insert("x-eva-agent", "active".parse().unwrap());
        Arc::make_mut(&mut st.cfg).server.browser_access = Some(owner.clone());
        st.db.direct_chat = true;
        let reply = st.db.append_message("eva", "assistant", "demo", "Review").unwrap();
        let item = Pending::default();
        item.stage_note(&st.db, "Reports", "Use short summaries.", "preference").unwrap();
        item.publish(&st.db, "eva", "", reply.id).unwrap();
        let list = || Request::List { message: None };
        let post = |state: &crate::AppState, peer, headers, body| {
            handle(State(state.clone()), peer, headers, Path("eva".into()), Json(body))
        };
        assert_eq!(post(&st, peer, h.clone(), list()).await.status(), 403);
        Arc::make_mut(&mut st.cfg).server.chat_access = Some(owner.clone());
        for missing in ["origin", "x-eva-agent", "x-eva-browser", "cf-access-jwt-assertion"] {
            let mut denied = h.clone();
            denied.remove(missing);
            assert_eq!(post(&st, peer, denied, list()).await.status(), 403, "{missing}");
        }
        let mut forged = h.clone();
        let other = assertion(json!({"email":"other@example.com"}));
        forged.insert("cf-access-jwt-assertion", other.parse().unwrap());
        assert_eq!(post(&st, peer, forged.clone(), list()).await.status(), 403);
        let outside = Some(Extension(ConnectInfo("192.0.2.10:4310".parse().unwrap())));
        assert_eq!(post(&st, outside, h.clone(), list()).await.status(), 403);
        let mut mobile = h.clone();
        mobile.insert("user-agent", "Mozilla/5.0 Mobile".parse().unwrap());
        let result = post(&st, peer, mobile, list()).await;
        assert_eq!(result.status(), 200);
        assert_eq!(result.headers()["cache-control"], "no-store");
        let bytes = axum::body::to_bytes(result.into_body(), 4096).await.unwrap();
        let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(data["hosted"], true);
        assert_eq!(data["items"][0]["draft"]["title"], "Reports");
        let key = data["items"][0]["id"].as_str().unwrap();
        let apply = Request::Apply { id: key.into(), was: Default::default(), setup: None };
        assert_eq!(post(&st, peer, h.clone(), apply).await.status(), 403);
        let dismiss = || Request::Dismiss { ids: vec![key.into()] };
        assert_eq!(post(&st, peer, forged, dismiss()).await.status(), 403);
        let cfg = Arc::make_mut(&mut st.cfg);
        cfg.server.chat_access = None;
        cfg.server.work_access = Some(owner);
        assert_eq!(post(&st, peer, h.clone(), dismiss()).await.status(), 403);
        eva_worklevel::set(dir.path(), WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
        let pending = || st.db.open_conn().unwrap().query_row(
            "SELECT count(*) FROM agent_suggestions WHERE id=?1", [key], |r| r.get::<_, i64>(0),
        ).unwrap();
        assert_eq!(pending(), 1);
        assert_eq!(post(&st, peer, h, dismiss()).await.status(), 200);
        assert_eq!(pending(), 0);
    }

    #[tokio::test]
    async fn verified_hub_owner_can_read_usage_and_edit_only_agent_notes() {
        use crate::{agent_spaces, agent_usage};
        use axum::{
            extract::{Path, State},
            Json,
        };
        let dir = tempfile::tempdir().unwrap();
        let mut st = crate::asking_off::tests::state(dir.path(), None);
        let (owner, mut h) = demo();
        let peer = Some(Extension(ConnectInfo("127.0.0.1:4310".parse().unwrap())));
        Arc::make_mut(&mut st.cfg).server.work_access = Some(owner);
        eva_worklevel::set(
            dir.path(),
            WorkLevel::Turbo,
            eva_worklevel::SetFrom::Computer,
        )
        .unwrap();
        h.insert("x-eva-agent", "active".parse().unwrap());
        let usage = |headers| {
            agent_usage::handle(
                State(st.clone()),
                peer.clone(),
                headers,
                Ok(Json(serde_json::from_value(json!({"days":7})).unwrap())),
            )
        };
        let read = |headers| {
            agent_spaces::notes::inspect(
                State(st.clone()),
                peer.clone(),
                headers,
                Path("eva".into()),
            )
        };
        let save = |headers, revision| {
            agent_spaces::notes::update(
                State(st.clone()),
                peer.clone(),
                headers,
                Path("eva".into()),
                Ok(Json(
                    serde_json::from_value(json!({
                        "revision":revision, "preferences":"Keep it short.", "facts":""
                    }))
                    .unwrap(),
                )),
            )
        };
        let sign = |email: &str| {
            provider::sign_rs256(
                &json!({"alg":"RS256","kid":"demo"}),
                &json!({"iss":"https://demo.cloudflareaccess.com","aud":["demo-app"],"sub":"demo",
                "type":"app","email":email,"exp":chrono::Utc::now().timestamp()+300}),
                provider::KEY_DER,
            )
        };
        for token in ["invalid".into(), sign("other@example.com")] {
            h.insert("cf-access-jwt-assertion", token.parse().unwrap());
            assert_eq!(usage(h.clone()).await.status(), 403);
            assert_eq!(read(h.clone()).await.status(), 403);
            assert_eq!(save(h.clone(), 0).await.status(), 403);
        }
        h.insert(
            "cf-access-jwt-assertion",
            sign("owner@example.com").parse().unwrap(),
        );
        let mut missing = h.clone();
        missing.remove("x-eva-agent");
        assert_eq!(save(missing, 0).await.status(), 403);
        assert_eq!(usage(h.clone()).await.status(), 200);
        assert_eq!(save(h.clone(), 0).await.status(), 200);
        assert_eq!(save(h.clone(), 0).await.status(), 409);
        let reply = read(h.clone()).await;
        assert_eq!(reply.status(), 200);
        assert_eq!(reply.headers()["cache-control"], "no-store");
        let data = axum::body::to_bytes(reply.into_body(), 4096).await.unwrap();
        let data: serde_json::Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(data["memory"]["preferences"], "Keep it short.");
        assert_eq!(data["notes_only"], true);
        assert_eq!(data["revision"], 1);
        assert!(
            serde_json::from_value::<agent_spaces::notes::Update>(json!({
                "revision":1,"preferences":"","facts":"","options":{"full":true}
            }))
            .is_err()
        );
        assert_eq!(
            agent_spaces::save(
                State(st.clone()),
                peer.clone(),
                h.clone(),
                Ok(Json(json!({})))
            )
            .await
            .status(),
            403
        );
        assert_eq!(save(h, 1).await.status(), 200);
        let prefs = agent_spaces::load(&st.db, "eva").unwrap().unwrap();
        let options = serde_json::to_value(prefs.options).unwrap();
        assert_eq!(options["shared_memory"], true);
        assert_eq!(options["full"], false);
    }

    #[tokio::test]
    async fn rotation_never_uses_an_expired_or_different_teams_key_set() {
        #[derive(Clone, Default)]
        struct Keys(Arc<AtomicUsize>);
        impl PublicKeys for Keys {
            fn load(&self, _: &str) -> Option<JwkSet> {
                (self.0.fetch_add(1, Ordering::Relaxed) == 0).then_some(JwkSet { keys: vec![] })
            }
        }
        let source = Keys::default();
        let slot = tokio::sync::Mutex::new(None);
        assert!(public_keys(&slot, "a", source.clone()).await.is_some());
        assert!(public_keys(&slot, "a", source.clone()).await.is_some());
        slot.lock().await.as_mut().unwrap().fetched -= Duration::from_secs(301);
        assert!(public_keys(&slot, "a", source.clone()).await.is_none());
        assert!(public_keys(&slot, "a", source.clone()).await.is_none());
        assert!(public_keys(&slot, "b", source.clone()).await.is_none());
        assert_eq!(source.0.load(Ordering::Relaxed), 3);
    }
}
