//! Public reads in a fresh hosted Kitesurf page. No browser profile, cookies,
//! model-supplied script or local browser connection crosses this boundary.
use crate::{
    is_host_allowed, public_page_candidate, validate_url, ApiKey, FallbackBackend, HostResolver,
    PageContent, SystemResolver, WebBackend, WebConfig, WebError,
};
use serde_json::{json, Value};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tungstenite::{
    client::IntoClientRequest,
    client_tls_with_config,
    http::{HeaderValue, Request},
    protocol::WebSocketConfig,
    Message, WebSocket,
};
use url::Url;

pub const KITESURF_KEYS: [&str; 5] = [
    "EVA_KITESURF_URL",
    "EVA_KITESURF_CLIENT_ID",
    "EVA_KITESURF_CLIENT_SECRET",
    "EVA_KITESURF_ACCOUNT_ID",
    "EVA_KITESURF_API_TOKEN",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hosted {
    Managed {
        account: ApiKey,
        token: Option<ApiKey>,
    },
    Worker {
        endpoint: ApiKey,
        id: Option<ApiKey>,
        secret: Option<ApiKey>,
    },
    Conflict,
}

impl WebConfig {
    /// Keep a Worker's origin and its Access token together in the environment.
    /// The fixed Browser Run service can also use Eva's owner-only secrets file.
    pub fn with_owner_browser(
        self,
        dir: &std::path::Path,
        get: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let config = self.with_hosted_browser(get);
        if config.kitesurf.is_some() {
            return config;
        }
        let path = dir.join("secrets.env");
        let Ok(meta) = path.symlink_metadata() else {
            return config;
        };
        if !meta.is_file() {
            return config;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return config;
            }
        }
        let Ok(txt) = std::fs::read_to_string(path) else {
            return config;
        };
        config.with_hosted_browser(|name| {
            if !matches!(name, "EVA_KITESURF_ACCOUNT_ID" | "EVA_KITESURF_API_TOKEN") {
                return None;
            }
            txt.lines()
                .filter_map(|line| line.split_once('='))
                .find(|(k, _)| k.trim() == name)
                .map(|(_, v)| {
                    v.trim()
                        .trim_matches('"')
                        .trim_matches(char::from(39))
                        .to_string()
                })
        })
    }

    /// The endpoint and both credentials come from the owner process together.
    /// A workspace setting must never be able to redirect a service token.
    pub fn with_hosted_browser(mut self, get: impl Fn(&str) -> Option<String>) -> Self {
        let key = |n: usize| get(KITESURF_KEYS[n]).and_then(ApiKey::new);
        self.kitesurf = match (key(0), key(3)) {
            (Some(endpoint), None) => Some(Hosted::Worker {
                endpoint,
                id: key(1),
                secret: key(2),
            }),
            (None, Some(account)) => Some(Hosted::Managed {
                account,
                token: key(4),
            }),
            (Some(_), Some(_)) => Some(Hosted::Conflict),
            _ => None,
        };
        self
    }
}

fn settings() -> WebError {
    WebError::ServiceError(
        "Check the Kitesurf HTTPS origin and both Access credentials on this computer.".into(),
    )
}
fn failed() -> WebError {
    WebError::Transport(
        "Could not read the public page with Kitesurf. Check the Worker and its Access policy."
            .into(),
    )
}

impl Hosted {
    pub(crate) fn reader(&self, cfg: &WebConfig) -> impl WebBackend {
        let mut local = cfg.clone();
        local.kitesurf = None;
        local.firecrawl = None;
        Reader {
            hosted: self.clone(),
            local,
            resolver: SystemResolver,
            browser: Socket,
        }
    }

    fn request(
        &self,
        resolver: &dyn HostResolver,
    ) -> Result<(Request<()>, Vec<std::net::SocketAddr>), WebError> {
        let Self::Worker {
            endpoint,
            id,
            secret,
        } = self
        else {
            return Err(settings());
        };
        let raw = endpoint.expose();
        let mut url = Url::parse(raw).map_err(|_| settings())?;
        if url.scheme() != "https"
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !public_page_candidate(raw)
        {
            return Err(settings());
        }
        let addresses = validate_url(raw, &[], resolver)
            .map_err(|_| settings())?
            .resolved;
        url.set_scheme("wss").map_err(|_| settings())?;
        url.set_path("/devtools/page/kitesurf");
        let mut req = url.as_str().into_client_request().map_err(|_| settings())?;
        for (name, value) in [
            ("CF-Access-Client-Id", id),
            ("CF-Access-Client-Secret", secret),
        ] {
            let mut field = HeaderValue::from_str(value.as_ref().ok_or_else(settings)?.expose())
                .map_err(|_| settings())?;
            field.set_sensitive(true);
            req.headers_mut().insert(name, field);
        }
        Ok((req, addresses))
    }
}

trait Browser: Send + Sync {
    fn open(
        &self,
        request: (Request<()>, Vec<std::net::SocketAddr>),
        target: &str,
        timeout: Duration,
        limit: usize,
    ) -> Result<PageContent, WebError>;
}

struct Reader<R, B> {
    hosted: Hosted,
    local: WebConfig,
    resolver: R,
    browser: B,
}

impl<R: HostResolver, B: Browser> WebBackend for Reader<R, B> {
    fn read_page(&self, raw: &str) -> Result<PageContent, WebError> {
        let url = Url::parse(raw.trim())
            .map_err(|_| WebError::InvalidUrl("Check the page address.".into()))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(WebError::InvalidUrl(
                "Use a page address without sign-in details.".into(),
            ));
        }
        // Explicitly opened hosts may be internal even when they have public-looking names.
        if !public_page_candidate(raw)
            || is_host_allowed(
                url.host_str().unwrap_or_default(),
                &self.local.allowed_hosts,
            )
        {
            return FallbackBackend::new(self.local.clone()).read_page(raw);
        }
        let target = validate_url(raw, &[], &self.resolver)?;
        match &self.hosted {
            Hosted::Managed { account, token } => {
                return markdown(
                    account,
                    token.as_ref(),
                    target.url.as_str(),
                    &self.local,
                    &crate::UreqTransport,
                )
            }
            Hosted::Conflict => {
                return Err(WebError::ServiceError(
                    "Choose either a Kitesurf Worker or a Browser Run account.".into(),
                ))
            }
            Hosted::Worker { .. } => {}
        }
        let request = self.hosted.request(&self.resolver)?;
        let page = self.browser.open(
            request,
            target.url.as_str(),
            self.local.timeout,
            self.local.max_response_bytes,
        )?;
        if !public_page_candidate(&page.final_url) {
            return Err(WebError::InvalidRedirect(
                "Kitesurf returned a non-public address.".into(),
            ));
        }
        validate_url(&page.final_url, &[], &self.resolver)?;
        Ok(page)
    }
}

struct Socket;
impl Browser for Socket {
    fn open(
        &self,
        (request, addresses): (Request<()>, Vec<std::net::SocketAddr>),
        target: &str,
        timeout: Duration,
        limit: usize,
    ) -> Result<PageContent, WebError> {
        let until = Instant::now() + timeout.min(Duration::from_secs(90));
        let remaining = || {
            until
                .checked_duration_since(Instant::now())
                .ok_or_else(failed)
        };
        let mut tcp = None;
        for address in addresses {
            if let Ok(stream) =
                TcpStream::connect_timeout(&address, remaining()?.min(Duration::from_secs(5)))
            {
                tcp = Some(stream);
                break;
            }
        }
        let stream = tcp.ok_or_else(failed)?;
        stream
            .set_read_timeout(Some(remaining()?))
            .map_err(|_| failed())?;
        stream
            .set_write_timeout(Some(remaining()?))
            .map_err(|_| failed())?;
        let clock = stream.try_clone().map_err(|_| failed())?;
        let bound = limit.min(8 * 1024 * 1024).saturating_mul(6) + 65536;
        let config = WebSocketConfig::default()
            .max_message_size(Some(bound))
            .max_frame_size(Some(bound));
        // A single handshake on a validated address. Never follow a redirect with Access headers.
        let (mut socket, _) =
            client_tls_with_config(request, stream, Some(config), None).map_err(|_| failed())?;
        read(&mut socket, target, limit, || {
            let left = remaining()?;
            clock.set_read_timeout(Some(left)).map_err(|_| failed())?;
            clock.set_write_timeout(Some(left)).map_err(|_| failed())
        })
    }
}

// Kitesurf's page endpoint answers Page.navigate when the document has loaded.
// Return rendered text, including client-rendered pages, without executing model input.
fn read<S: std::io::Read + std::io::Write>(
    ws: &mut WebSocket<S>,
    target: &str,
    limit: usize,
    mut check: impl FnMut() -> Result<(), WebError>,
) -> Result<PageContent, WebError> {
    let mut call = |id: u32, method: &str, params: Value| -> Result<Value, WebError> {
        check()?;
        ws.send(Message::text(
            json!({"id":id,"method":method,"params":params}).to_string(),
        ))
        .map_err(|_| failed())?;
        loop {
            check()?;
            let frame = ws.read().map_err(|_| failed())?;
            if frame.is_close() {
                return Err(failed());
            }
            let Message::Text(text) = frame else { continue };
            let v: Value = serde_json::from_str(&text).map_err(|_| failed())?;
            if v["method"] == "Network.responseReceived" && v["params"]["type"] == "Document" {
                if let Some(status) = v["params"]["response"]["status"].as_f64() {
                    if status >= 400.0 {
                        return Err(WebError::HttpStatus {
                            status: status as u16,
                            message: String::new(),
                        });
                    }
                }
            }
            if v["id"] != id {
                continue;
            }
            if v.get("error").is_some()
                || v["result"].get("exceptionDetails").is_some()
                || v["result"]["errorText"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
            {
                return Err(failed());
            }
            return v.get("result").cloned().ok_or_else(failed);
        }
    };
    call(1, "Network.enable", json!({}))?;
    call(2, "Page.navigate", json!({"url":target}))?;
    let expression=format!("({{url:location.href,title:document.title.slice(0,512),text:(document.body?.innerText || '').slice(0,{})}})",limit.saturating_add(1));
    let out = call(
        3,
        "Runtime.evaluate",
        json!({"expression":expression,"returnByValue":true}),
    )?;
    let _ = ws.close(None);
    let value = &out["result"]["value"];
    let text = value["text"].as_str().ok_or_else(failed)?;
    if text.len() > limit {
        return Err(WebError::ResponseTooLarge { limit_bytes: limit });
    }
    if text.trim().is_empty() {
        return Err(WebError::InvalidResponse(
            "Kitesurf found no readable page text.".into(),
        ));
    }
    Ok(PageContent {
        final_url: value["url"].as_str().ok_or_else(failed)?.to_string(),
        title: value["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string),
        markdown: text.trim().to_string(),
    })
}

// Cloudflare also hosts Kitesurf directly. A Browser Run token is accepted
// only by the fixed API origin. The shared HTTP transport follows no redirects.
fn markdown(
    account: &ApiKey,
    token: Option<&ApiKey>,
    target: &str,
    config: &WebConfig,
    transport: &dyn crate::HttpTransport,
) -> Result<PageContent, WebError> {
    let bad =
        || WebError::ServiceError("Check the Kitesurf account ID and Browser Run token.".into());
    let account = account.expose();
    let token = token.ok_or_else(bad)?.expose();
    if account.len() != 32
        || !account.bytes().all(|b| b.is_ascii_hexdigit())
        || token.contains(char::is_whitespace)
    {
        return Err(bad());
    }
    let req=crate::HttpRequest {
        method:crate::HttpMethod::Post,
        url:format!("https://api.cloudflare.com/client/v4/accounts/{account}/browser-run/markdown?browser=kitesurf"),
        headers:vec![("Content-Type".into(),"application/json".into()), ("Authorization".into(),format!("Bearer {token}"))],
        body:Some(json!({"url":target}).to_string().into_bytes()),
        timeout:config.timeout, max_response_bytes:config.max_response_bytes, resolved_addrs:None,
    };
    let reply = transport.send(req)?;
    if !(200..300).contains(&reply.status) {
        return Err(WebError::HttpStatus {
            status: reply.status,
            message: "Cloudflare Browser Run could not read this page.".into(),
        });
    }
    let fail = || WebError::InvalidResponse("Kitesurf returned no readable Markdown.".into());
    let value: Value = serde_json::from_slice(&reply.body).map_err(|_| fail())?;
    if value["success"] != true {
        return Err(fail());
    }
    let markdown = value["result"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(fail)?;
    Ok(PageContent {
        final_url: target.to_string(),
        title: None,
        markdown: markdown.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HttpRequest, HttpResponse, HttpTransport};
    use std::net::{SocketAddr, TcpListener};

    struct Dns;
    impl HostResolver for Dns {
        fn resolve(&self, domain: &str, port: u16) -> Result<Vec<SocketAddr>, WebError> {
            // Synthetic public classification only. No connection to this address.
            let octet = if domain == "private.example.com" {
                127
            } else {
                42
            };
            Ok(vec![SocketAddr::from(([octet, 0, 0, 1], port))])
        }
    }

    fn hosted(url: &str) -> Hosted {
        WebConfig::default()
            .with_hosted_browser(|name| match name {
                "EVA_KITESURF_URL" => Some(url.to_owned()),
                "EVA_KITESURF_CLIENT_ID" => Some("demo-client".into()),
                "EVA_KITESURF_CLIENT_SECRET" => Some("demo-value".into()),
                _ => None,
            })
            .kitesurf
            .unwrap()
    }
    struct Render;
    impl Browser for Render {
        fn open(
            &self,
            (req, _): (Request<()>, Vec<SocketAddr>),
            target: &str,
            _: Duration,
            _: usize,
        ) -> Result<PageContent, WebError> {
            assert_eq!(
                req.uri().to_string(),
                "wss://browser.example.com/devtools/page/kitesurf"
            );
            assert_eq!(req.headers()["CF-Access-Client-Id"], "demo-client");
            assert!(req.headers()["CF-Access-Client-Secret"].is_sensitive());
            assert!(!format!("{req:?}").contains("demo-value"));
            assert_eq!(target, "https://example.com/public");
            Ok(PageContent {
                final_url: "https://private.example.com/".into(),
                title: None,
                markdown: "blocked".into(),
            })
        }
    }

    #[test]
    fn hosted_browser_keeps_private_addresses_and_credentials_out_of_page_requests() {
        let c = hosted("https://browser.example.com");
        assert!(!format!("{c:?}").contains("demo-value"));
        for bad in [
            "http://browser.example.com",
            "https://private.example.com",
            "https://example.com/?key=1",
            "https://example.com/api",
            "https://localhost",
        ] {
            assert!(hosted(bad).request(&Dns).is_err());
        }
        let reader = Reader {
            hosted: c,
            local: WebConfig::default(),
            resolver: Dns,
            browser: Render,
        };
        for url in [
            "https://private.example.com/",
            "http://127.0.0.1/",
            "https://user@example.com/",
            "https://example.com/public",
        ] {
            assert!(reader.read_page(url).is_err());
        }
    }

    struct Cloud(u16);
    impl HttpTransport for Cloud {
        fn send(&self, req: HttpRequest) -> Result<HttpResponse, WebError> {
            assert_eq!(req.method, crate::HttpMethod::Post);
            assert_eq!(req.url,format!("https://api.cloudflare.com/client/v4/accounts/{}/browser-run/markdown?browser=kitesurf","a".repeat(32)));
            assert_eq!(req.headers[1].1, "Bearer demo-value");
            assert_eq!(
                serde_json::from_slice::<Value>(&req.body.unwrap()).unwrap(),
                json!({"url":"https://example.com/"})
            );
            let body = if self.0 == 200 {
                json!({"success":true,"result":"# A rendered page"})
            } else {
                json!({"error":"demo-value"})
            };
            Ok(HttpResponse {
                status: self.0,
                headers: vec![],
                body: body.to_string().into_bytes(),
            })
        }
    }
    #[test]
    fn managed_kitesurf_uses_only_the_browser_run_api_and_rejects_redirects() {
        let key = ApiKey::new("demo-value");
        let account = ApiKey::new("a".repeat(32)).unwrap();
        let ask = |account: &ApiKey, status| {
            markdown(
                account,
                key.as_ref(),
                "https://example.com/",
                &WebConfig::default(),
                &Cloud(status),
            )
        };
        assert_eq!(ask(&account, 200).unwrap().markdown, "# A rendered page");
        assert!(ask(&ApiKey::new("../wrong").unwrap(), 200).is_err());
        for status in [302, 401, 429, 503] {
            assert!(!ask(&account, status)
                .unwrap_err()
                .to_string()
                .contains("demo-value"));
        }
    }

    #[test]
    fn page_protocol_ignores_events_and_reports_rendered_text() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            for method in ["Network.enable", "Page.navigate", "Runtime.evaluate"] {
                let m: Value =
                    serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
                assert_eq!(m["method"], method);
                let mut reply = json!({"id":m["id"],"result":{}});
                if method == "Page.navigate" {
                    assert_eq!(m["params"]["url"], "https://example.com/");
                    socket
                        .send(Message::text(
                            r#"{"method":"Page.loadEventFired","params":{}}"#,
                        ))
                        .unwrap();
                }
                if method == "Runtime.evaluate" {
                    assert_eq!(m["params"]["returnByValue"], true);
                    assert!(!m["params"]["expression"]
                        .as_str()
                        .unwrap()
                        .contains("example.com"));
                    reply["result"]["result"]["value"] = json!({"url":"https://example.com/next","title":"Sample","text":"Rendered text"});
                }
                socket.send(Message::text(reply.to_string())).unwrap();
            }
        });
        let stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (mut client, _) =
            tungstenite::client(format!("ws://{addr}/devtools/page/kitesurf"), stream).unwrap();
        let page = read(&mut client, "https://example.com/", 1024, || Ok(())).unwrap();
        assert_eq!(page.markdown, "Rendered text");
        assert_eq!(page.final_url, "https://example.com/next");
        server.join().unwrap();
    }
}
