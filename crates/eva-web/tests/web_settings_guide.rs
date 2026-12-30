#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::{PreviewScenario, PreviewServer};
use std::time::Instant;

#[test]
fn appearance_palettes_preserve_device_mode_contrast_and_browser_preferences() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping palette checks. No headless browser installed.");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1360, 860, false), (390, 844, true), (320, 640, false)] {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let url = format!("http://{addr}/#/settings");
        session
            .open_and_wait(
                &url,
                width,
                height,
                dark,
                "!!document.querySelector('#settings-palette-classic')",
                "appearance settings",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session
            .eval_promise(include_str!("fixtures/settings-palettes.js"), deadline, "color palettes")
            .unwrap();
        assert_eq!(result, serde_json::json!([]), "palettes at {width}x{height}");

        // A fresh document on the same origin keeps the last successful choice.
        session.navigate_and_wait_dom_ready("about:blank", deadline, "leave Eva").unwrap();
        session.navigate_and_wait_dom_ready(&url, deadline, "return to Eva").unwrap();
        let restored = session
            .eval_promise(
                "[document.documentElement.dataset.palette, document.documentElement.dataset.themeChoice]",
                deadline,
                "restored appearance",
            )
            .unwrap();
        handle.stop();
        assert_eq!(restored, serde_json::json!(["ocean", "system"]));
    }
}

#[test]
fn a_service_is_not_explained_as_a_server_of_your_own() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    let addr = handle.addr();
    wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
    let url = format!("http://{addr}/#/settings");
    session.navigate_and_wait_dom_ready(&url, deadline, "settings").unwrap();
    let explained = session
        .eval_promise(
            r#"import("/ui/view-settings.js").then(({ laneKindExplanation }) =>
                ["Anthropic", "Google Gemini", "OpenAI", "OpenRouter", "DeepSeek", "xAI", "Groq", "Mistral", "Together",
                    "OpenAI-compatible server", "openai"].map(laneKindExplanation))"#,
            deadline,
            "explanations",
        )
        .unwrap();
    handle.stop();
    let mut words = vec!["A model service Eva can send requests to."; 9];
    words.extend(["A model server on this or another computer."; 2]);
    assert_eq!(explained, serde_json::json!(words));
}

#[test]
fn a_delayed_setup_check_preserves_chat_input_and_local_previews() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for action in ["preview", "draft", "untouched"] {
        let handle =
            PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::NothingSetUp)
                .expect("bind loopback preview")
                .spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/settings"),
                390,
                844,
                false,
                "!!document.querySelector('#settings-guide-open')",
                "settings before first visit to Chat",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open settings");
        let result = session
            .eval_promise(
                &include_str!("fixtures/settings-arrival.js").replace("__ACTION__", action),
                deadline,
                "delayed first-run checks",
            )
            .expect("evaluate first-run check");
        handle.stop();
        assert_eq!(result, serde_json::json!("ok"), "first visit with {action}");
    }
}

#[test]
fn settings_hub_keeps_chat_defaults_explicit_at_every_width() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1360, 860, false), (390, 844, true), (320, 640, false)] {
        let handle =
            PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::NothingSetUp)
                .expect("bind loopback preview")
                .spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/first-steps"),
                width,
                height,
                dark,
                "!!document.querySelector('#first-steps-ask-btn:disabled')",
                "first steps without a model",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open first steps");
        let issues = session
            .eval_promise(
                include_str!("fixtures/settings-hub.js"),
                deadline,
                "settings navigation and explicit Chat defaults",
            )
            .expect("evaluate settings navigation");
        handle.stop();
        assert_eq!(
            issues,
            serde_json::json!([]),
            "settings at {width}x{height}"
        );
    }
}

#[test]
fn web_search_settings_preserve_the_chosen_mode_and_only_test_on_request() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    // The sample has the search endpoint but does not normally advertise the setting.
    let before = r#"
        const get = window.fetch.bind(window);
        window.searchTrials = 0;
        window.fetch = async (input, init) => {
          const url = new URL(input.url || input, location.href);
          if (url.origin !== location.origin) throw Error("external request");
          if (url.pathname === "/api/settings/web-search/try") {
            window.searchTrials++;
            return Response.json({source:"SearXNG", results:2, millis:100});
          }
          const response = await get(input, init);
          if (url.pathname === "/api/settings/web-search") {
            return Response.json({ ...await response.json(), kitesurf: true });
          }
          if (url.pathname !== "/api/health") return response;
          const health = await response.json();
          health.features.push("web_search");
          return Response.json(health);
        };"#;
    session.send_command("Page.addScriptToEvaluateOnNewDocument", serde_json::json!({ "source": before }),
        deadline, "preview search settings").unwrap();
    for (width, height, dark) in [(1360, 860, false), (390, 844, true), (320, 640, false)] {
        let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = server.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session.open_and_wait(&format!("http://{addr}/#/settings"), width, height, dark,
            "!!document.querySelector('#web-search-sources')", "web search settings", DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        let result = session.eval_promise(include_str!("fixtures/settings-web-search.js"), deadline, "search settings").unwrap();
        server.stop();
        assert_eq!(result, serde_json::json!("ok"), "web search at {width}x{height}");
    }
}

#[test]
fn health_checks_explain_a_broken_settings_file_and_repair_it() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1360, 860, false), (390, 844, true)] {
        let handle = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview").spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/settings"),
                width,
                height,
                dark,
                "!!document.querySelector('#settings-diagnostics-panel')",
                "Health checks in Settings",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open settings");
        let issues = session
            .eval_promise(include_str!("fixtures/health-checks.js"), deadline, "repair from Settings")
            .expect("evaluate health checks");
        handle.stop();
        assert_eq!(issues, serde_json::json!([]), "health checks at {width}x{height}");
    }
}

#[test]
fn settings_guide_reviews_in_english_and_swedish_without_a_model() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (320, 740, true)] {
        let handle =
            PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::NothingSetUp)
                .expect("bind loopback preview")
                .spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/first-steps"),
                width,
                height,
                dark,
                "!!document.querySelector('#first-steps-ask-btn:disabled')",
                "first steps without a model",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open first steps");
        let issues = session
            .eval_promise(
                include_str!("fixtures/settings-guide.js"),
                deadline,
                "settings guide browser checks",
            )
            .expect("evaluate settings guide");
        handle.stop();
        assert_eq!(issues, serde_json::json!([]), "guide at {width}x{height}");
    }
}
