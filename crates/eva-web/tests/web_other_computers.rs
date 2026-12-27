#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT,
};
use eva_web::preview::PreviewServer;

fn on_each<const N: usize>(script: &str, task: &str, sizes: [(u32, u32, bool); N]) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for (width, height, dark) in sizes {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let page = format!("http://{addr}/#/settings");
        let ready = "!!document.querySelector('#settings-guide-open')";
        session.open_and_wait(&page, width, height, dark, ready, task, DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        let result = session.eval_promise(script, deadline, task);
        handle.stop();
        assert_eq!(result.unwrap(), serde_json::json!("ok"), "{task} at {width}x{height}");
    }
}

#[test]
fn every_computer_is_a_group_in_the_side_bar_that_moves_and_folds() {
    let sizes = [(1280, 800, false), (390, 844, true), (320, 640, false)];
    on_each(include_str!("fixtures/other-computers.js"), "the computers in the side bar", sizes);
}

/// With fourteen own chats in tall windows, and two in one of 1024 by 700.
#[test]
fn other_computers_stay_in_sight_beside_many_own_chats_and_are_searched() {
    let sizes = [(1440, 900, false), (1360, 820, false), (1024, 700, false), (390, 844, true)];
    on_each(include_str!("fixtures/hub-crowd.js"), "a full side bar", sizes);
}

#[test]
fn computer_group_menu_opens_name_and_nicknames_directly() {
    let sizes = [(1280, 800, false), (390, 844, true), (320, 640, false)];
    on_each(include_str!("fixtures/hub-nicknames-direct.js"), "direct nicknames window", sizes);
}
