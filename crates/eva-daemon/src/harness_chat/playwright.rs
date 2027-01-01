//! Native Chat takes only the image returned by this screenshot call. Text from
//! a web page or a tool is never a filename to open.
use super::*;
use crate::sent_files::{self, Arrived};
use base64::{engine::general_purpose::STANDARD, Engine};
use eva_plugins::access::{Answer, Own, Says, Who};

pub(super) const SCREENSHOT: &str = "browser_take_screenshot";
pub(super) const GUIDE: &str = "\nFor a Playwright screenshot in Chat, call browser_take_screenshot without filename. Eva attaches its image directly to this reply. Do not use send_file, search the host or start a job to deliver it.";

fn format(name: &str) -> Option<&'static str> {
    match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some("jpeg"),
        "png" => Some("png"),
        "webp" => Some("webp"),
        _ => None,
    }
}

fn required(def: &McpToolDef, field: &str) -> bool {
    def.input_schema["required"].as_array().is_some_and(|fields| fields.iter().any(|k| k == field))
}

/// Older Playwright builds require type, newer ones may require scale.
/// Fill only supported missing fields. Full schema validation still follows.
pub(super) fn defaults(def: &McpToolDef, args: &mut Value) {
    if def.name != SCREENSHOT || !args.is_object() { return; }
    let file_type = args["filename"].as_str().and_then(format);
    for (field, value) in [("type", file_type.unwrap_or("png")), ("scale", "css")] {
        let schema = &def.input_schema["properties"][field];
        let supported = schema["enum"].as_array().is_some_and(|items| items.iter().any(|v| v == value))
            || schema["default"] == value;
        if supported && (required(def, field) || field == "type" && file_type.is_some())
            && args.get(field).is_none() && eva_harness::schema::validate(schema, &json!(value)).is_ok()
        {
            args[field] = json!(value);
        }
    }
}

/// The pinned server returns bytes only without a filename. In Chat a simple
/// image name labels the attachment. Leave explicit host paths as requested.
pub(super) fn inline_label(def: &McpToolDef, args: &mut Value) -> Option<String> {
    let name = args["filename"].as_str()?;
    if required(def, "filename") || name.len() > 120 || name.starts_with('.')
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_. ".contains(&c))
        || format(name).is_none()
    {
        return None;
    }
    args.as_object_mut()?.remove("filename")?.as_str().map(str::to_string)
}

pub(super) struct Shot {
    name: String,
    data: Vec<u8>,
}

pub(super) fn image(mime: &str, data: &str, label: Option<String>) -> Option<Shot> {
    let ext = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/webp" => "webp",
        _ => return None,
    };
    if data.len() > sent_files::IMAGE_BYTES.div_ceil(3) * 4 { return None; }
    let data = STANDARD.decode(data).ok()?;
    if data.len() > sent_files::IMAGE_BYTES || sent_files::image_type(&data) != Some(mime) {
        return None;
    }
    let name = label.filter(|s| format(s) == Some(ext)).unwrap_or_else(|| format!("screenshot.{ext}"));
    Some(Shot { name, data })
}

#[derive(Default)]
pub(super) struct Screenshots(Mutex<Vec<Arrived>>);

impl Screenshots {
    pub(super) fn received(&self, db: &EvaDb, shot: Option<Shot>) -> ToolOutput {
        let Some(shot) = shot else {
            return ToolOutput::err("Playwright returned no usable image. Try the viewport once with type png and no filename. Do not look for files, use send_file or start a job.");
        };
        let mut pending = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if pending.len() >= sent_files::PER_MESSAGE {
            return ToolOutput::err("This reply already has its limit of screenshots.");
        }
        let Ok(file) = crate::chat_files::screenshot(db, &shot.name, &shot.data) else {
            return ToolOutput::err("Eva could not save the screenshot for this chat. Do not search other folders.");
        };
        pending.push(file);
        ToolOutput::ok(
            "The screenshot is ready and Eva will attach it to your answer in this chat. No further delivery step is needed. Do not use send_file, link a path, search for files or start another job.",
            "Captured a screenshot for this chat",
        )
    }

    pub(super) fn attach(&self, db: &EvaDb, reply: &mut crate::db::ChatMessage) -> Result<(), String> {
        for file in self.0.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            crate::chat_files::attach_screenshot(db, reply, file)?;
        }
        Ok(())
    }
}

/// Unlike a terminal command, one daemon hosts many unrelated sessions.
pub(super) struct WorkBrowser {
    pub mode: Box<dyn Fn() -> Mode + Send + Sync>,
    pub serves: Box<dyn Fn(u16) -> bool + Send + Sync>,
    pub files: eva_webtools::project_files::ProjectFiles,
}

impl WorkBrowser {
    fn project_html(raw: &str, folder: &Path) -> bool {
        url::Url::parse(raw).is_ok_and(|u| u.scheme() == "file" && u.host().is_none()
            && matches!(u.path().to_ascii_lowercase().rsplit('.').next(), Some("html" | "htm")))
            && eva_webtools::project_files::is_of_project(raw, folder)
    }

    pub(super) fn preview(&self, raw: &str, folder: &Path) -> Option<String> {
        if !Self::project_html(raw, folder) { return None; }
        self.files.address(raw, folder)
    }

    pub(super) fn owns(&self, raw: &str, folder: &Path) -> bool {
        Self::project_html(raw, folder) || eva_webtools::port_on_this_computer(raw).is_some_and(|port|
            !eva_approvals::is_port_of_eva(port) && (self.files.is_at(port) || (self.serves)(port)))
    }
}

// Ordinary public pages, including articles. Leave account actions, opaque
// paths and addresses with parameters for the owner to check.
fn reading_page(url: &url::Url) -> bool {
    if url.port().is_some() || url.query().is_some() || url.fragment().is_some() { return false; }
    let path = url.path().to_ascii_lowercase();
    path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))
        && !path.split('/').any(|part| part.starts_with('.') ||
            ["logout","log-out","signout","sign-out","delete","remove","unsubscribe","revoke",
             "confirm","approve","accept","purchase","checkout","authorize","oauth","reset","token"]
                .iter().any(|action| part.contains(action)))
}

/// Playwright marks every navigation as destructive because navigating can
/// discard the current page. Never turn this into a grant for all URLs.
pub(super) fn navigation(
    answer: &mut Answer,
    def: &McpToolDef,
    arguments: &Value,
    app: &App,
    who: Who<'_>,
    resolver: &dyn eva_webtools::HostResolver,
    preview: impl Fn(&str) -> bool,
) {
    if def.name != "browser_navigate" || app.account.service != "playwright"
        || answer.says == Says::Off || answer.step.refused().is_some()
        || !answer.step.findings.iter().any(|f| f.reason == reason::PLUGIN_DESTRUCTIVE)
    {
        return;
    }
    // Both launchers of the bundled server use --isolated.
    let Who::Agent { mode, .. } = who else { return };
    let automatic = matches!(mode, Mode::Everything(_))
        && !matches!(app.account.access.tools.get(&def.name), Some(Own::Ask))
        && !answer.tool.fresh()
        && def.input_schema["properties"].as_object().is_some_and(|p| p.len() == 1 && p.get("url").is_some_and(|url| url["type"] == "string"))
        && arguments.as_object().is_some_and(|o| o.len() == 1)
        && arguments["url"].as_str().is_some_and(|raw| {
            preview(raw) || (eva_webtools::public_page_candidate(raw)
                && url::Url::parse(raw).is_ok_and(|url| reading_page(&url))
                && eva_webtools::validate_url(raw, &[], resolver).is_ok())
        });
    answer.step.findings.retain(|f| f.reason != reason::PLUGIN_DESTRUCTIVE);
    answer.step = answer.step.clone().with(Some(if automatic { reason::PAGE_STEP } else { reason::CHECK_ADDRESS }));
    answer.always = false;
    answer.session_reads = None;
    answer.chosen = false;
    answer.says = if eva_approvals::decide(mode, &answer.step) == Verdict::Run { Says::Allow } else { Says::Ask };
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_plugins::access::Caller;

    #[test]
    fn screenshot_defaults_follow_only_the_advertised_format_and_scale() {
        let mut def: McpToolDef = serde_json::from_value(json!({
            "name": SCREENSHOT,
            "inputSchema":{"type":"object","properties":{
                "type":{"type":"string","enum":["png","jpeg"]},
                "scale":{"type":"string","enum":["css","device"]},
                "filename":{"type":"string"}
            },"required":["type","scale"]}
        })).unwrap();
        let mut args = json!({});
        defaults(&def, &mut args);
        assert_eq!(args, json!({"type":"png","scale":"css"}));
        eva_harness::schema::validate(&def.input_schema, &args).unwrap();
        let mut args = json!({"filename":"demo.jpg","scale":"device"});
        defaults(&def, &mut args);
        assert_eq!(inline_label(&def, &mut args).as_deref(), Some("demo.jpg"));
        assert_eq!(args, json!({"type":"jpeg","scale":"device"}));
        let mut args = json!({"filename":"../other.png","type":"unknown"});
        defaults(&def, &mut args);
        assert!(inline_label(&def, &mut args).is_none());
        assert_eq!(args["filename"], "../other.png");
        assert_eq!(args["type"], "unknown");
        assert!(eva_harness::schema::validate(&def.input_schema, &args).is_err());
        def.input_schema["properties"]["type"]["enum"] = json!(["other"]);
        def.input_schema["required"] = json!(["type"]);
        let mut args = json!({});
        defaults(&def, &mut args);
        assert_eq!(args, json!({}));
        assert!(eva_harness::schema::validate(&def.input_schema, &args).is_err());
        let png = STANDARD.encode(b"\x89PNG\r\n\x1a\n");
        assert!(image("image/jpeg", &png, None).is_none());
        assert!(image("image/png", "!", None).is_none());
        assert!(image("image/png", &STANDARD.encode(b"not an image"), None).is_none());
        assert!(image("text/html", &png, None).is_none());
        assert!(image("image/png", &png, None).is_some());
        let custom = PluginConsent::custom(&eva_mcp::CustomMcpServer::new_http(
            "playwright", "Playwright", "http://127.0.0.1:8001"
        ));
        assert!(!custom.playwright);
    }

    struct Resolve(bool);
    impl eva_webtools::HostResolver for Resolve {
        fn resolve(&self, _: &str, port: u16) -> Result<Vec<std::net::SocketAddr>, eva_webtools::WebError> {
            let ip = if self.0 { [128, 0, 0, 1] } else { [127, 0, 0, 1] };
            Ok(vec![(ip, port).into()])
        }
    }

    #[test]
    fn playwright_navigation_checks_private_targets_without_calling_them_destructive() {
        let mut app = App::custom("Browser");
        app.account.service = "playwright".into();
        app.account.id = "demo".into();
        let def: McpToolDef = serde_json::from_value(json!({
            "name":"browser_navigate",
            "inputSchema":{"type":"object","properties":{"url":{"type":"string"}},"required":["url"]},
            "annotations":{"readOnlyHint":false,"destructiveHint":true}
        })).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("demo.html");
        std::fs::write(&file, "<p>Example</p>").unwrap();
        let local = url::Url::from_file_path(file).unwrap();
        let preview = WorkBrowser {
            mode: Box::new(|| Mode::Everything(Default::default())),
            serves: Box::new(|port| port == 8123),
            files: Default::default(),
        };
        let judge = |app: &App, url: &str, mode: Mode, public: bool| {
            let who = Who::Agent { id:"eva", chat:Some("demo"), mode };
            let args = json!({"url":url});
            let mut answer = app.decide(&def, &args, Path::new("."), &Caller { who, only_reads:false });
            navigation(&mut answer, &def, &args, app, who, &Resolve(public), |raw| preview.owns(raw,dir.path()));
            answer
        };
        let mode = Mode::Everything(Default::default());
        let public = "https://example.com/";
        for page in [public, "https://example.com/docs/topic", local.as_str(), "http://127.0.0.1:8123/demo.html"] {
            assert_eq!(eva_approvals::decide(mode, &judge(&app, page, mode, true).step), Verdict::Run);
        }
        assert!(preview.preview(local.as_str(),dir.path()).unwrap().starts_with("http://127.0.0.1:"));
        for (addr, resolved, mode) in [
            ("http://127.0.0.1:8001", true, mode),
            ("https://example.com/docs?token=sample",true,mode),
            (local.as_str(),true,Mode::Strict),
            ("http://localhost:8123/demo.html",true,Mode::Smart),
            ("http://192.0.2.10", true, mode),
            ("https://example.com/logout", true, mode),
            (public, false, mode),
            (public, true, Mode::Strict),
        ] {
            let answer = judge(&app, addr, mode, resolved);
            assert!(!answer.chosen && !answer.always && answer.session_reads.is_none());
            assert!(answer.step.findings.iter().any(|f| f.reason == reason::CHECK_ADDRESS));
            assert!(!answer.step.findings.iter().any(|f| f.reason == reason::PLUGIN_DESTRUCTIVE));
            assert!(matches!(eva_approvals::decide(mode, &answer.step), Verdict::Ask(_)));
        }
        let custom = judge(&App::custom("Playwright"), public, mode, true);
        assert!(!custom.step.findings.iter().any(|f| matches!(f.reason, reason::CHECK_ADDRESS | reason::PAGE_STEP)));
        assert!(matches!(eva_approvals::decide(mode, &custom.step), Verdict::Ask(_)));
        app.account.access.tools.insert(def.name.clone(), Own::Ask);
        assert!(matches!(eva_approvals::decide(mode, &judge(&app, public, mode, true).step), Verdict::Ask(_)));
        app.account.access.tools.insert(def.name.clone(), Own::Off);
        assert_eq!(judge(&app, public, mode, true).says, Says::Off);
    }
}
