#![forbid(unsafe_code)]
//! The calm layout: panels, menus, references between chats and the companion's place.

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use serde_json::json;
use std::time::{Duration, Instant};

const HELPERS: &str = include_str!("fixtures/look-common.js");

/// Run one fixture on a fresh preview, once for each size.
fn run(name: &str, script: &str, sizes: &[(u32, u32, bool)]) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for &(width, height, dark) in sizes {
        let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = server.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/"),
                width,
                height,
                dark,
                "!!document.querySelector('#chat-input')",
                "chat ready",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session
            .eval_promise(&format!("(async () => {{\n{HELPERS}\n{script}\n}})()"), deadline, name)
            .unwrap();
        server.stop();
        assert_eq!(result, json!("ok"), "{name} at {width}x{height}");
    }
}

#[test]
fn the_companion_comes_back_from_a_cancelled_drag_and_never_covers_words() {
    run(
        "companion stays free",
        include_str!("fixtures/look-pet.js"),
        &[(1440, 900, false), (1100, 800, true), (390, 844, false)],
    );
}

#[test]
fn one_menu_opens_on_chats_messages_agents_and_projects_from_mouse_keys_and_touch() {
    run(
        "menus",
        include_str!("fixtures/look-menu.js"),
        &[(1440, 900, false), (390, 844, true)],
    );
}

#[test]
fn a_mention_is_found_shown_sent_as_a_link_and_opened() {
    run(
        "mentions",
        include_str!("fixtures/look-mentions.js"),
        &[(1280, 800, false), (390, 844, true)],
    );
}

#[test]
fn work_without_a_project_offers_only_what_helps_then() {
    run(
        "empty Work",
        include_str!("fixtures/work-empty.js"),
        &[(1440, 900, false), (390, 844, true)],
    );
}

/// One page at several widths. What is typed, scrolled and chosen has to survive every step.
#[test]
fn the_list_and_the_overview_step_aside_when_there_is_no_room_and_come_back() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    let addr = server.addr();
    wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
    session
        .open_and_wait(
            &format!("http://{addr}/#/"),
            1920,
            900,
            false,
            "!!document.querySelector('#one-list .chat-thread-item')",
            "the list is there",
            DEFAULT_STATE_WAIT_TIMEOUT,
        )
        .unwrap();
    let steps = include_str!("fixtures/look-panes.js");
    for (step, width) in [
        ("start", 1920), ("laptop", 1193), ("narrow", 760), ("phone", 390),
        ("narrow again", 760), ("wide again", 1500),
    ] {
        session
            .send_command(
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": width, "height": 900, "deviceScaleFactor": 1, "mobile": false }),
                deadline.min(Instant::now() + Duration::from_secs(10)),
                step,
            )
            .unwrap();
        let script = format!("(async () => {{\n{HELPERS}\nconst step = {};\n{steps}\n}})()", json!(step));
        assert_eq!(session.eval_promise(&script, deadline, step).unwrap(), json!("ok"), "{step}");
    }
    server.stop();
}
