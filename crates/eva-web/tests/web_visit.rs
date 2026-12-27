//! Opening the Eva of another computer: what this Eva's page offers, and what the page there does.
#![forbid(unsafe_code)]

use eva_web::headless::{find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT, DEFAULT_STATE_WAIT_TIMEOUT};
use eva_web::preview::PreviewServer;

const SIZES: [(u32, u32, bool); 3] = [(1280, 800, false), (900, 700, true), (390, 844, true)];

/// Run a script on the page at `hash`, once for each size, on a port that `ports` offers.
fn run(script: &str, hash: &str, ready: &str, ports: std::ops::RangeInclusive<u16>) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping the Eva of another computer. No headless browser installed.");
        return;
    };
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for (width, height, dark) in SIZES {
        let server = ports.clone().find_map(|port| PreviewServer::bind(&format!("127.0.0.1:{port}")).ok()).expect("a free port").spawn();
        wait_for_http_ready(server.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let url = format!("http://{}/{hash}", server.addr());
        session.open_and_wait(&url, width, height, dark, ready, "the page", DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        let result = session.eval_promise(script, deadline, "another computer");
        server.stop();
        assert_eq!(result.unwrap(), serde_json::json!("ok"), "at {width}x{height}");
    }
}

#[test]
fn a_press_opens_the_eva_of_another_computer_and_a_link_only_asks() {
    run(include_str!("fixtures/open-computer.js"), "#/settings", "!!document.querySelector('#settings-guide-open')", 0..=0);
}

#[test]
fn the_page_of_another_computer_keeps_no_sign_in_and_says_where_it_is() {
    let link = "#pair=0123456789abcdef0123456789abcdef&at=gpu-box&home=127.0.0.1%3A4310";
    run(include_str!("fixtures/visit.js"), link, "!!document.querySelector('#chat-input')", 24320..=24339);
}
