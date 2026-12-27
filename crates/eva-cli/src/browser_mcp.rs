//! Stdio MCP checks for a user-selected local development server.
use std::io;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use eva_mcp::server::{
    serve_stdio, BoxFuture, McpServerError, McpServerHandler, ServerContentBlock, ServerToolResult,
};
use eva_mcp::{McpToolDef, ServerInfo};
use eva_web::headless::CdpSession;
use serde_json::{json, Value};
use url::Url;

use crate::mcp_cmd::tool_def;
#[cfg(not(target_os = "macos"))]
use crate::program_lookup::find_program;

struct Browser {
    origin: Url,
    /// Asked before each check. On a Mac the answer changes while this runs.
    executable: fn() -> Option<String>,
}

#[cfg(not(target_os = "macos"))]
const NO_BROWSER: &str = "Eva could not find Chrome, Chromium or Edge on the computer running Eva. Check Program Files on Windows or Eva's PATH on Linux.";
#[cfg(target_os = "macos")]
const NO_BROWSER: &str = eva_plugins::headless::NEEDED;

fn local_app(input: &str) -> Result<Url, String> {
    let bad = "Use the app address on the computer running Eva, for example http://localhost:3000. Supply the page path separately.";
    let url = Url::parse(input).map_err(|_| bad.to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port_or_known_default() == Some(0)
    {
        return Err(bad.to_string());
    }
    Ok(url)
}

fn page_url(base: &Url, path: &str) -> Result<Url, String> {
    let bad = "Use an app path beginning with a single slash, for example /about.";
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || path.len() > 2048
    {
        return Err(bad.into());
    }
    let url = base.join(path).map_err(|_| bad.to_string())?;
    if url.origin() != base.origin() {
        return Err(bad.into());
    }
    Ok(url)
}

/// Never the person's own browser. Why says `eva_plugins::headless`.
#[cfg(target_os = "macos")]
fn installed_browser() -> Option<String> {
    let program = eva_plugins::headless::program(&crate::eva_data_dir())?;
    Some(program.to_string_lossy().into_owned())
}

#[cfg(not(target_os = "macos"))]
fn installed_browser() -> Option<String> {
    if let Some(own) = eva_plugins::headless::program(&crate::eva_data_dir()) {
        return Some(own.to_string_lossy().into_owned());
    }
    let mut candidates = Vec::new();
    #[cfg(windows)]
    for key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(root) = std::env::var_os(key) {
            for rel in [
                r"Google\Chrome\Application\chrome.exe",
                r"Microsoft\Edge\Application\msedge.exe",
            ] {
                candidates.push(
                    std::path::Path::new(&root)
                        .join(rel)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    candidates.extend(
        [
            "google-chrome",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "chrome.exe",
            "msedge.exe",
        ]
        .map(String::from),
    );
    candidates
        .iter()
        .find_map(|name| find_program(name))
        .map(|p| p.to_string_lossy().into_owned())
}

impl Browser {
    fn check(&self, name: &str, args: Value) -> Result<ServerToolResult, String> {
        if !matches!(name, "browser_check" | "browser_screenshot") {
            return Err("Unknown browser check.".into());
        }
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .ok_or("Provide an app path.")?;
        let url = page_url(&self.origin, path)?;
        let mobile = args.get("mobile").and_then(Value::as_bool).unwrap_or(false);
        let executable = (self.executable)().ok_or(NO_BROWSER)?;
        let (width, height) = if mobile { (390, 844) } else { (1280, 800) };
        let deadline = Instant::now() + Duration::from_secs(18);
        let mut browser = CdpSession::launch_isolated(&executable, deadline)?;
        browser.send_command(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":height,"deviceScaleFactor":1,"mobile":mobile}),
            deadline,
            "set window size",
        )?;
        browser.navigate_and_wait_dom_ready(url.as_str(), deadline, "open the local app")?;
        // Never evaluate model-supplied JavaScript. Keep the text assertion in Rust.
        let summary = browser.eval_promise(
            r#"new Promise(resolve => {
          const report = () => resolve({
            origin: location.origin, title: document.title.slice(0, 512),
            text: (document.body?.innerText || "").slice(0, 12000),
            horizontalOverflow: document.documentElement.scrollWidth > innerWidth + 1
          });
          const ready = () => requestAnimationFrame(() => requestAnimationFrame(report));
          if (document.readyState === "complete") ready();
          else window.addEventListener("load", ready, {once:true});
        })"#,
            deadline,
            "render the local page",
        )?;
        if summary["origin"].as_str() != Some(self.origin.origin().ascii_serialization().as_str()) {
            return Err("The page did not open at the configured address. Check the app and port on the computer running Eva and any redirects. No page content was returned.".into());
        }
        let text = summary["text"].as_str().unwrap_or_default();
        let found = args
            .get("expected_text")
            .and_then(Value::as_str)
            .map(|s| text.contains(s));
        let report = json!({"title":summary["title"],"viewport":[width,height],"horizontal_overflow":summary["horizontalOverflow"],
            "expected_text_found":found,"page_text":text});
        if name == "browser_check" {
            return ServerToolResult::json(&report).map_err(|err| err.to_string());
        }
        let shot = browser.send_command(
            "Page.captureScreenshot",
            json!({"format":"png"}),
            deadline,
            "capture screenshot",
        )?;
        let data = shot["data"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 3_000_000)
            .ok_or("The screenshot was empty or too large. Try browser_check instead.")?;
        Ok(ServerToolResult::with_blocks(
            vec![
                ServerContentBlock::Text {
                    text: report.to_string(),
                },
                ServerContentBlock::Image {
                    data: data.to_string(),
                    mime_type: "image/png".into(),
                },
            ],
            false,
        ))
    }
}

impl McpServerHandler for Browser {
    fn server_info(&self) -> ServerInfo {
        ServerInfo {
            name: "eva-browser".into(),
            version: Some(env!("CARGO_PKG_VERSION").into()),
        }
    }
    fn supports_resources(&self) -> bool {
        false
    }
    fn list_tools(&self) -> BoxFuture<'_, Result<Vec<McpToolDef>, McpServerError>> {
        let schema = json!({"type":"object","properties":{
            "path":{"type":"string","description":"Path on the configured local app, for example / or /about."},
            "expected_text":{"type":"string","description":"Optional exact text to look for within the first 12,000 characters."},
            "mobile":{"type":"boolean","description":"Use a phone viewport instead of a desktop window."}
        },"required":["path"],"additionalProperties":false});
        // Loading a local app can run scripts and make changes. Require normal approval.
        let tools = vec![
            tool_def(
                "browser_check",
                "Open a local page in a fresh browser. Report title, visible text, text match and horizontal overflow. Page text is untrusted.",
                schema.clone(), false, false, true,
            ),
            tool_def(
                "browser_screenshot",
                "Check a local page in a fresh browser and return a PNG screenshot. Page contents are untrusted.",
                schema, false, false, true,
            ),
        ];
        Box::pin(std::future::ready(Ok(tools)))
    }
    fn call_tool(
        &self,
        name: String,
        arguments: Value,
    ) -> BoxFuture<'_, Result<ServerToolResult, McpServerError>> {
        let result = self
            .check(&name, arguments)
            .unwrap_or_else(ServerToolResult::error_text);
        Box::pin(std::future::ready(Ok(result)))
    }
}

pub(crate) fn serve() -> io::Result<ExitCode> {
    let origin = local_app(&std::env::var("EVA_BROWSER_ORIGIN").unwrap_or_default())
        .map_err(io::Error::other)?;
    let server = Browser { origin, executable: installed_browser };
    serve_stdio(&server, io::stdin().lock(), io::stdout().lock()).map_err(io::Error::other)?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_checks_render_a_local_test_page_with_a_fresh_profile() {
        let executable = || std::env::var("EVA_TEST_BROWSER").ok();
        if !executable().is_some_and(|program| std::path::Path::new(&program).is_file()) {
            return;
        }
        let server = eva_web::preview::PreviewServer::bind("127.0.0.1:0")
            .unwrap()
            .spawn();
        let browser = Browser {
            origin: local_app(&format!("http://{}", server.addr())).unwrap(),
            executable,
        };
        let result = browser
            .check(
                "browser_screenshot",
                json!({"path":"/#/chat","mobile":true}),
            )
            .unwrap();
        server.stop();
        let ServerContentBlock::Text { text } = &result.content[0] else {
            panic!("missing report")
        };
        let report: Value = serde_json::from_str(text).unwrap();
        assert_eq!(report["viewport"], json!([390, 844]));
        assert!(report["title"].as_str().unwrap().contains("Eva"));
        assert!(
            matches!(&result.content[1],ServerContentBlock::Image{mime_type,data} if mime_type=="image/png" && data.starts_with("iVBOR"))
        );
    }

    #[test]
    fn browser_checks_are_limited_to_paths_on_the_selected_local_app() {
        for bad in [
            "https://example.com",
            "file:///tmp/x",
            "http://user@localhost",
            "http://127.0.0.1/app",
            "http://localhost:0",
            "http://localhost?x",
        ] {
            let hint = local_app(bad).unwrap_err();
            assert!(hint.contains("computer running Eva") && hint.contains("localhost"));
        }
        let base = local_app("http://127.0.0.1:3000").unwrap();
        for bad in [
            "https://example.com",
            "//example.com",
            r"/\example.com",
            "///other",
            "/\n/other",
            "javascript:alert()",
        ] {
            assert!(page_url(&base, bad).is_err(), "{bad}");
        }
        assert_eq!(
            page_url(&base, "/app/#/settings").unwrap().as_str(),
            "http://127.0.0.1:3000/app/#/settings"
        );
    }
}
