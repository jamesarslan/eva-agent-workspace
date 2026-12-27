#![forbid(unsafe_code)]
//! Files that a person drops, pastes or chooses in Chat and Work.

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT,
};
use eva_web::preview::PreviewServer;

/// Run one fixture on a fresh preview, on a desktop and on a dark phone.
fn run(name: &str, script: &str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let script = format!("{}\n{script}", include_str!("fixtures/files-common.js"));
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (375, 812, true)] {
        let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = server.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let url = format!("http://{addr}/#/chat/eva/th-main");
        let ready = "!!document.querySelector('#chat-input')";
        session.open_and_wait(&url, width, height, dark, ready, "chat ready", DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        let result = session.eval_promise(&script, deadline, name).unwrap();
        server.stop();
        assert_eq!(result, serde_json::json!("ok"), "{name} at {width}x{height}");
    }
}

#[test]
fn files_dropped_on_a_chat_show_one_sheet_wait_in_the_draft_and_can_be_taken_out_while_sending() {
    run("files in Chat", include_str!("fixtures/files-chat.js"));
}

#[test]
fn files_dropped_on_a_work_session_go_with_its_message_and_its_folder_renews_itself() {
    run("files in Work", include_str!("fixtures/files-work.js"));
}

#[test]
fn a_new_work_session_takes_files_with_its_first_message_and_those_of_a_chat() {
    run("files of a new session", include_str!("fixtures/files-launch.js"));
}

#[test]
fn what_is_pressed_while_the_page_still_loads_is_kept_and_goes_on() {
    run("a slow computer", include_str!("fixtures/files-slow.js"));
}
