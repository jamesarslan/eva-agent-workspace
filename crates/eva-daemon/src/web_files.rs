//! Static web interface serving: build-hashed immutable caching, on-demand cached gzip
//! compression for text files, and single-stylesheet HTML rewriting.
#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::sync::{LazyLock, Mutex};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::AppState;

const IMMUTABLE_CACHE: &str = "private, max-age=31536000, immutable";

/// A shared path for the entire module graph. Relative imports inherit it, so a change to
/// even one embedded dependency gives every module a fresh URL, including same-version builds.
/// This is only a browser cache key, never a signature or an authorization credential.
pub(crate) fn web_asset_prefix() -> &'static str {
    static PREFIX: LazyLock<String> = LazyLock::new(|| {
        let mut hash = DefaultHasher::new();
        for path in eva_web::asset_paths() {
            path.hash(&mut hash);
            eva_web::asset(path).expect("listed asset").bytes.hash(&mut hash);
        }
        format!("assets/{:016x}/", hash.finish())
    });
    PREFIX.as_str()
}

fn rewrite_index_html(raw: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut linked_all = false;
    let script_replacement = format!("src=\"/app/{prefix}ui/");
    let css_replacement = format!("href=\"/app/{prefix}css/");
    for line in raw.split_inclusive('\n') {
        let trimmed = line.trim();
        let is_plain_css = trimmed.starts_with("<link ")
            && trimmed.ends_with('>')
            && !trimmed[1..trimmed.len() - 1].contains('<')
            && !eva_web::index_css_paths(trimmed).is_empty();
        if is_plain_css {
            if !linked_all {
                let indent = &line[..line.len() - line.trim_start().len()];
                out.push_str(indent);
                out.push_str(&format!(
                    "<link rel=\"stylesheet\" href=\"/app/{prefix}css/all.css\" />"
                ));
                if line.ends_with("\r\n") {
                    out.push_str("\r\n");
                } else if line.ends_with('\n') {
                    out.push('\n');
                }
                linked_all = true;
            }
            continue;
        }
        out.push_str(
            &line
                .replace("src=\"/ui/", &script_replacement)
                .replace("href=\"/css/", &css_replacement),
        );
    }
    out
}

fn rewritten_index_html() -> &'static str {
    static HTML: LazyLock<String> = LazyLock::new(|| {
        let raw = std::str::from_utf8(
            eva_web::asset("index.html").expect("embedded index.html").bytes,
        )
        .expect("index.html is UTF-8");
        rewrite_index_html(raw, web_asset_prefix())
    });
    HTML.as_str()
}

fn is_compressible(content_type: &str) -> bool {
    let media = content_type.split(';').next().unwrap_or("").trim();
    (media.len() >= 5 && media[..5].eq_ignore_ascii_case("text/"))
        || media.eq_ignore_ascii_case("application/javascript")
        || media.eq_ignore_ascii_case("application/json")
        || media.eq_ignore_ascii_case("application/manifest+json")
        || media.eq_ignore_ascii_case("image/svg+xml")
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    let mut gzip_q: Option<f32> = None;
    for value in headers.get_all(header::ACCEPT_ENCODING) {
        let Ok(text) = value.to_str() else { continue };
        for item in text.split(',') {
            let mut parts = item.split(';');
            let Some(coding) = parts.next().map(str::trim) else { continue };
            if !coding.eq_ignore_ascii_case("gzip") {
                continue;
            }
            let mut q = 1.0_f32;
            for param in parts {
                let Some((key, val)) = param.split_once('=') else { continue };
                if key.trim().eq_ignore_ascii_case("q") {
                    q = val
                        .trim()
                        .parse::<f32>()
                        .ok()
                        .filter(|v| v.is_finite() && *v >= 0.0)
                        .unwrap_or(0.0);
                }
            }
            gzip_q = Some(gzip_q.map_or(q, |prev| {
                if prev == 0.0 || q == 0.0 { 0.0 } else { prev.max(q) }
            }));
        }
    }
    gzip_q.is_some_and(|q| q > 0.0)
}

fn compress_if_smaller(raw: &[u8]) -> Option<Bytes> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
    encoder.write_all(raw).ok()?;
    let compressed = encoder.finish().ok()?;
    (compressed.len() < raw.len()).then(|| Bytes::from(compressed))
}

fn gzip_bytes(key: &str, raw: &[u8]) -> Option<Bytes> {
    static CACHE: LazyLock<Mutex<HashMap<String, Option<Bytes>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    if let Some(hit) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(key) {
        return hit.clone();
    }
    // Compress outside the lock so concurrent requests never block on level-6 deflate.
    let compressed = compress_if_smaller(raw);
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(key.to_owned())
        .or_insert_with(|| compressed)
        .clone()
}

pub(crate) fn serve_app_asset(st: &AppState, headers: &HeaderMap, path: &str) -> Response {
    if let Err(e) = crate::check_cf_access(&st.cfg, headers) {
        return ([(header::CACHE_CONTROL, "no-store")], e).into_response();
    }
    // Existing open clients can still request unversioned assets. A stale build prefix
    // must never silently resolve to a different build's JavaScript.
    let (hashed, asset_path) = match path
        .strip_prefix(web_asset_prefix())
        .filter(|file| file.starts_with("ui/") || file.starts_with("css/"))
    {
        Some(file) => (true, file),
        None => (false, path),
    };
    let Some(item) = eva_web::asset(asset_path) else {
        return (
            StatusCode::NOT_FOUND,
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                (header::CONTENT_SECURITY_POLICY, eva_web::CSP),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            "Not found",
        )
            .into_response();
    };

    let is_html = item.content_type.starts_with("text/html");
    let cache = if hashed && !is_html { IMMUTABLE_CACHE } else { "no-store" };
    let compressible = is_compressible(item.content_type);
    let cache_key = if asset_path.is_empty() || asset_path == "/" {
        "index.html"
    } else {
        asset_path.strip_prefix('/').unwrap_or(asset_path)
    };
    let raw: Cow<'static, [u8]> = if cache_key == "index.html" {
        Cow::Borrowed(rewritten_index_html().as_bytes())
    } else if is_html {
        let prefix = web_asset_prefix();
        Cow::Owned(
            std::str::from_utf8(item.bytes)
                .unwrap_or_default()
                .replace("src=\"/ui/", &format!("src=\"/app/{prefix}ui/"))
                .replace("href=\"/css/", &format!("href=\"/app/{prefix}css/"))
                .into_bytes(),
        )
    } else {
        Cow::Borrowed(item.bytes)
    };

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(item.content_type));
    resp_headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(eva_web::CSP));
    resp_headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    resp_headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));

    if compressible {
        resp_headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        if accepts_gzip(headers) {
            if let Some(gz) = gzip_bytes(cache_key, &raw) {
                resp_headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
                return (resp_headers, gz).into_response();
            }
        }
    }

    match raw {
        Cow::Borrowed(bytes) => (resp_headers, bytes).into_response(),
        Cow::Owned(bytes) => (resp_headers, bytes).into_response(),
    }
}

pub(crate) async fn app_index(State(st): State<AppState>, headers: HeaderMap) -> Response {
    serve_app_asset(&st, &headers, "index.html")
}

pub(crate) async fn app_asset(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(path): Path<String>,
) -> Response {
    serve_app_asset(&st, &headers, &path)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::build_router;
    use crate::tests::offline_state;

    /// One answer as it goes over the wire. A build of all crates lets `ureq` unpack answers by itself,
    /// and it then hides that they were compressed.
    struct Wire { status: u16, headers: Vec<(String, String)>, body: Vec<u8> }

    impl Wire {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
        }
    }

    fn wire(base: &str, path: &str, headers: &[(&str, &str)]) -> Wire {
        let host = base.strip_prefix("http://").unwrap();
        let mut stream = std::net::TcpStream::connect(host).unwrap();
        let sent: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{sent}\r\n").unwrap();
        let mut all = Vec::new();
        stream.read_to_end(&mut all).unwrap();
        let end = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(all[..end].to_vec()).unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let headers = head.lines().skip(1).filter_map(|l| l.split_once(": ")).map(|(k, v)| (k.into(), v.into())).collect();
        Wire { status, headers, body: all[end + 4..].to_vec() }
    }

    fn gunzip(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(bytes).read_to_end(&mut out).unwrap();
        out
    }

    /// `/app` serves `eva-web` with CSP, `nosniff`, and no-store HTML; rejects traversal;
    /// `/` redirects to the same interface; data routes keep their bearer check.
    #[tokio::test]
    async fn app_routes_serve_eva_web_with_headers_and_refuse_traversal() {
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let (redir, index, script, root, bad_statuses, raw_traversal, api_statuses) =
            tokio::task::spawn_blocking(move || {
                let no_redir = ureq::AgentBuilder::new().redirects(0).build();

                let r_redir = no_redir.get(&format!("{base}/app")).call().unwrap();
                let redir = (
                    r_redir.status(),
                    r_redir.header("location").unwrap_or("").to_string(),
                );

                let r_idx = ureq::get(&format!("{base}/app/")).call().unwrap();
                let index = (
                    r_idx.status(),
                    r_idx.header("content-type").unwrap_or("").to_string(),
                    r_idx.header("content-security-policy").unwrap_or("").to_string(),
                    r_idx.header("x-content-type-options").unwrap_or("").to_string(),
                    r_idx.header("cache-control").unwrap_or("").to_string(),
                    r_idx.into_string().unwrap(),
                );

                let r_js = ureq::get(&format!("{base}/app/ui/app.js")).call().unwrap();
                let script = (
                    r_js.status(),
                    r_js.header("content-type").unwrap_or("").to_string(),
                    r_js.header("content-security-policy").unwrap_or("").to_string(),
                    r_js.header("x-content-type-options").unwrap_or("").to_string(),
                    r_js.into_string().unwrap(),
                );

                let response = no_redir.get(&format!("{base}/")).call().unwrap();
                let root = (
                    response.status(),
                    response.header("location").unwrap_or("").to_string(),
                    response.header("cache-control").unwrap_or("").to_string(),
                );

                let status_of = |path: &str| -> u16 {
                    match ureq::get(&format!("{base}{path}")).call() {
                        Ok(r) => r.status(),
                        Err(ureq::Error::Status(code, _)) => code,
                        Err(e) => panic!("{path}: {e}"),
                    }
                };
                let bad_statuses = [
                    "/app/%2e%2e/Cargo.toml",
                    "/app/ui/..%2fCargo.toml",
                    "/app/..%5cCargo.toml",
                    "/app/does-not-exist",
                ]
                .map(status_of);

                // Raw TCP request so the client does not normalize `..` out of the request target.
                let mut stream = std::net::TcpStream::connect(addr).unwrap();
                stream
                    .write_all(
                        format!(
                            "GET /app/../Cargo.toml HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .unwrap();
                let mut raw_resp = String::new();
                stream.read_to_string(&mut raw_resp).unwrap();
                let raw_status_line = raw_resp.lines().next().unwrap_or("").to_string();

                let api_statuses = [
                    "/api/overview",
                    "/api/runs",
                    "/api/local/doctor",
                ]
                .map(status_of);

                (redir, index, script, root, bad_statuses, raw_status_line, api_statuses)
            })
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(redir, (308, "/app/".to_string()));
        assert_eq!(index.0, 200);
        assert_eq!(index.1, "text/html; charset=utf-8");
        assert_eq!(index.2, eva_web::CSP);
        assert_eq!(index.3, "nosniff");
        assert_eq!(index.4, "no-store");
        let prefix = web_asset_prefix();
        assert!(index.5.contains(&format!("src=\"/app/{prefix}ui/app.js\"")));
        assert!(index.5.contains(&format!("href=\"/app/{prefix}css/all.css\"")));
        assert!(!index.5.contains("css/tokens.css"));
        assert!(!index.5.contains("Try the new interface"));

        assert_eq!(script.0, 200);
        assert_eq!(script.1, "application/javascript; charset=utf-8");
        assert_eq!(script.2, eva_web::CSP);
        assert_eq!(script.3, "nosniff");
        assert_eq!(
            script.4.as_bytes(),
            eva_web::asset("ui/app.js").unwrap().bytes
        );

        assert_eq!(root, (307, "/app/".into(), "no-store".into()));

        assert_eq!(bad_statuses, [404, 404, 404, 404]);
        assert!(
            raw_traversal.starts_with("HTTP/1.1 404 "),
            "expected 404 for raw traversal, got: {raw_traversal}"
        );
        assert_eq!(api_statuses, [401, 401, 401]);
    }

    /// Build-hashed `/app/assets/<hash>/…` files are `private, max-age=31536000, immutable`;
    /// `index.html`, unhashed addresses, stale build hashes and every 404 stay `no-store`.
    #[tokio::test]
    async fn serve_app_asset_revalidates_the_entire_module_graph() {
        let dir = std::env::temp_dir().join(format!(
            "eva-d-cache-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let prefix = web_asset_prefix();
            for html_url in [format!("{base}/app/"), format!("{base}/app/index.html")] {
                let response = ureq::get(&html_url).call().unwrap();
                assert_eq!(response.header("cache-control"), Some("no-store"), "{html_url}");
            }
            for asset in ["ui/app.js", "ui/router.js", "css/tokens.css", "css/all.css"] {
                let unhashed_url = format!("{base}/app/{asset}");
                let response = ureq::get(&unhashed_url).call().unwrap();
                assert_eq!(response.header("cache-control"), Some("no-store"), "{unhashed_url}");
                assert_eq!(
                    response.into_string().unwrap().as_bytes(),
                    eva_web::asset(asset).unwrap().bytes
                );

                let hashed_url = format!("{base}/app/{prefix}{asset}");
                let response = ureq::get(&hashed_url).call().unwrap();
                assert_eq!(
                    response.header("cache-control"),
                    Some(IMMUTABLE_CACHE),
                    "{hashed_url}"
                );
                assert_eq!(
                    response.into_string().unwrap().as_bytes(),
                    eva_web::asset(asset).unwrap().bytes
                );
            }
            for path in [
                "assets/obsolete/ui/app.js".to_string(),
                "assets/obsolete/css/all.css".to_string(),
                "tests/fixtures/prior-client.html".to_string(),
                format!("{prefix}index.html"),
                format!("{prefix}ui/does-not-exist.js"),
            ] {
                let url = format!("{base}/app/{path}");
                match ureq::get(&url).call() {
                    Err(ureq::Error::Status(404, resp)) => {
                        assert_eq!(resp.header("cache-control"), Some("no-store"), "{url}");
                    }
                    other => panic!("expected 404 for {url}, got {other:?}"),
                }
            }
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The browser keeps the fragment through the redirect, loads the current module
    /// graph and shows its sign-in screen without sending API credentials to the server.
    #[tokio::test]
    async fn root_opens_current_interface_in_headless_browser() {
        use eva_web::headless::{CdpSession, HEADLESS_TEST_TIMEOUT};
        let Some(browser_bin) = eva_web::headless::find_headless_browser() else {
            eprintln!("skipping headless browser test: no chromium/chrome found");
            return;
        };
        let dir = std::env::temp_dir().join(format!("eva-root-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let mut cdp = CdpSession::launch(browser_bin, std::time::Instant::now() + HEADLESS_TEST_TIMEOUT)
                .expect("launch headless browser");
            let ready = r#"(() => {
                const signIn = document.getElementById('signin-view');
                if (!signIn || signIn.hidden) return false;
                const modules = performance.getEntriesByType('resource').filter(r => r.name.endsWith('/ui/router.js'));
                if (!modules.some(r => r.name.includes('/app/assets/'))) return false;
                return location.pathname + location.hash;
            })()"#;
            for (hash, expected) in [
                ("#/work", "/app/#/work"),
                ("#/ops/connection", "/app/#/settings"),
                ("#/chat", "/app/#/chat"),
                ("#/chat/forge", "/app/#/chat/forge"),
                ("#/chat/forge/saved-1", "/app/#/chat/forge/saved-1"),
                ("#/inbox", "/app/#/inbox"),
            ] {
                let url = format!("{base}/{hash}");
                let landed = cdp.open_and_wait(&url, 412, 850, true, ready, "current sign-in", Duration::from_secs(20)).unwrap();
                assert_eq!(landed, expected);
            }
        }).await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `/app` routes follow the same Cloudflare Access allowlist as `/`.
    #[tokio::test]
    async fn app_routes_enforce_cf_access_like_dashboard() {
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        state.cfg = Arc::new(cfg);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let got = tokio::task::spawn_blocking(move || {
            let no_redir = ureq::AgentBuilder::new().redirects(0).build();
            let call = |path: &str, email: Option<&str>| -> u16 {
                let mut req = no_redir.get(&format!("{base}{path}"));
                if let Some(e) = email {
                    req = req.set("cf-access-authenticated-user-email", e);
                }
                match req.call() {
                    Ok(r) => r.status(),
                    Err(ureq::Error::Status(code, _)) => code,
                    Err(e) => panic!("{path}: {e}"),
                }
            };
            [
                call("/", None),
                call("/app", None),
                call("/app/", None),
                call("/app/ui/app.js", None),
                call("/", Some("owner@example.com")),
                call("/app", Some("owner@example.com")),
                call("/app/", Some("owner@example.com")),
                call("/app/ui/app.js", Some("owner@example.com")),
            ]
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(got, [403, 403, 403, 403, 307, 308, 200, 200]);
    }

    #[tokio::test]
    async fn gzip_serves_compressed_text_only_when_accepted_and_sets_vary() {
        let dir = std::env::temp_dir().join(format!("eva-d-gzip-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let prefix = web_asset_prefix();
            let text_cases: [(&str, Vec<u8>); 5] = [
                ("/app/", rewritten_index_html().as_bytes().to_vec()),
                (&format!("/app/{prefix}ui/app.js"), eva_web::asset("ui/app.js").unwrap().bytes.to_vec()),
                (&format!("/app/{prefix}css/all.css"), eva_web::all_css().as_bytes().to_vec()),
                ("/app/favicon.svg", eva_web::asset("favicon.svg").unwrap().bytes.to_vec()),
                ("/app/manifest.webmanifest", eva_web::asset("manifest.webmanifest").unwrap().bytes.to_vec()),
            ];

            for (path, expected) in &text_cases {
                // Without Accept-Encoding: uncompressed, but Vary: Accept-Encoding is still sent.
                let plain = wire(&base, path, &[]);
                assert_eq!(plain.header("content-encoding"), None, "{path}");
                assert_eq!(plain.header("vary"), Some("Accept-Encoding"), "{path}");
                assert_eq!(&plain.body, expected, "{path}");

                // With gzip accepted: compressed, smaller, Vary present, and decodes to exact bytes.
                let gz = wire(&base, path, &[("Accept-Encoding", "br, gzip;q=0.8")]);
                assert_eq!(gz.header("content-encoding"), Some("gzip"), "{path}");
                assert_eq!(gz.header("vary"), Some("Accept-Encoding"), "{path}");
                let body = gz.body;
                assert!(body.len() < expected.len(), "{path}: {} >= {}", body.len(), expected.len());
                assert_eq!(&gunzip(&body), expected, "{path}");

                // With gzip;q=0: explicitly declined, so answer uncompressed with Vary.
                for declined in ["gzip;q=0", "gzip; q=0.0", "deflate, gzip;q=0, br"] {
                    let resp = wire(&base, path, &[("Accept-Encoding", declined)]);
                    assert_eq!(resp.header("content-encoding"), None, "{path} ({declined})");
                    assert_eq!(resp.header("vary"), Some("Accept-Encoding"), "{path} ({declined})");
                    assert_eq!(&resp.body, expected, "{path} ({declined})");
                }
            }

            // Binary image is never gzipped and needs no Vary: Accept-Encoding.
            let png = wire(&base, "/app/eva-180.png", &[("Accept-Encoding", "gzip")]);
            assert_eq!(png.header("content-encoding"), None);
            assert_eq!(png.header("vary"), None);
            assert_eq!(png.body, eva_web::asset("eva-180.png").unwrap().bytes);
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        // Files that do not shrink under gzip are never sent compressed.
        assert!(compress_if_smaller(b"ok").is_none());
    }

    #[tokio::test]
    async fn served_index_links_one_stylesheet_matching_all_parts_in_order() {
        let dir = std::env::temp_dir().join(format!("eva-d-css-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let prefix = web_asset_prefix();
            let html = ureq::get(&format!("{base}/app/")).call().unwrap().into_string().unwrap();
            let style_links: Vec<&str> = html
                .lines()
                .map(str::trim)
                .filter(|line| line.contains("<link") && line.contains("rel=\"stylesheet\""))
                .collect();
            assert_eq!(
                style_links,
                vec![format!("<link rel=\"stylesheet\" href=\"/app/{prefix}css/all.css\" />")]
            );

            let resp = ureq::get(&format!("{base}/app/{prefix}css/all.css")).call().unwrap();
            assert_eq!(resp.status(), 200);
            assert_eq!(resp.header("content-type"), Some("text/css; charset=utf-8"));
            assert_eq!(resp.header("cache-control"), Some(IMMUTABLE_CACHE));
            let served_css = resp.into_string().unwrap();

            let raw_index = std::str::from_utf8(eva_web::asset("index.html").unwrap().bytes).unwrap();
            let parts = eva_web::index_css_paths(raw_index);
            assert!(parts.len() >= 45);
            let mut expected = String::new();
            for path in &parts {
                expected.push_str(std::str::from_utf8(eva_web::asset(path).unwrap().bytes).unwrap());
                expected.push('\n');
            }
            assert_eq!(served_css, expected);

            // Individual stylesheets remain available for already-open pages.
            let single = ureq::get(&format!("{base}/app/css/tokens.css")).call().unwrap();
            assert_eq!(single.status(), 200);
            assert_eq!(single.header("cache-control"), Some("no-store"));
            assert_eq!(
                single.into_string().unwrap().as_bytes(),
                eva_web::asset("css/tokens.css").unwrap().bytes
            );
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn access_check_precedes_serving_and_never_advertises_caching() {
        let dir = std::env::temp_dir().join(format!("eva-d-acl-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        state.cfg = Arc::new(cfg);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let prefix = web_asset_prefix();
            for path in [
                "/app/".to_string(),
                format!("/app/{prefix}ui/app.js"),
                format!("/app/{prefix}css/all.css"),
                "/app/ui/app.js".to_string(),
                "/app/assets/obsolete/ui/app.js".to_string(),
            ] {
                let url = format!("{base}{path}");
                match ureq::get(&url).set("Accept-Encoding", "gzip").call() {
                    Err(ureq::Error::Status(403, resp)) => {
                        assert_eq!(resp.header("cache-control"), Some("no-store"), "{path}");
                        assert_eq!(resp.header("content-encoding"), None, "{path}");
                        assert_eq!(resp.header("vary"), None, "{path}");
                        let body = resp.into_string().unwrap();
                        assert!(body.contains("Cloudflare Zero Trust Access"), "{path}: {body}");
                    }
                    other => panic!("expected 403 for {path}, got {other:?}"),
                }
            }

            let ok = wire(&base, &format!("/app/{prefix}css/all.css"),
                &[("cf-access-authenticated-user-email", "owner@example.com"), ("Accept-Encoding", "gzip")]);
            assert_eq!(ok.status, 200);
            assert_eq!(ok.header("cache-control"), Some(IMMUTABLE_CACHE));
            assert_eq!(ok.header("content-encoding"), Some("gzip"));
            assert_eq!(ok.header("vary"), Some("Accept-Encoding"));
            assert_eq!(gunzip(&ok.body), eva_web::all_css().as_bytes());
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
