#![forbid(unsafe_code)]
//! Speaking into the message box of Chat and Work. The microphone is a tone that the page makes
//! itself, so no test asks a browser for a real one, and the preview stands in for the speech engine.

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

/// Run one fixture on a fresh preview, on a desktop and on a dark phone.
fn run(name: &str, page: &str, script: &str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let script = format!("{}\n{script}", include_str!("fixtures/voice-common.js"));
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (375, 812, true)] {
        let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = server.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let url = format!("http://{addr}/#{page}");
        let ready = "!!document.querySelector('#chat-input, #work-composer-input')";
        session.open_and_wait(&url, width, height, dark, ready, "message box", DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        // A browser lets sound begin only on a page where somebody has pressed something.
        let press = serde_json::json!({ "expression": "1", "userGesture": true });
        session.send_command("Runtime.evaluate", press, deadline, "a first press").unwrap();
        let result = session.eval_promise(&script, deadline, name).unwrap();
        server.stop();
        assert_eq!(result, serde_json::json!("ok"), "{name} at {width}x{height}");
    }
}

#[test]
fn paired_recording_stays_with_its_computer_and_thread() {
    run("speaking in paired chats", "/chat/eva/th-main", include_str!("fixtures/voice-peer.js"));
}

#[test]
fn spoken_words_go_to_the_caret_in_chat_and_send_takes_them_along_once() {
    run("speaking in Chat", "/chat/eva/th-main", include_str!("fixtures/voice-chat.js"));
}

#[test]
fn spoken_words_stay_with_the_chat_where_they_began_and_nothing_is_kept_after_leaving() {
    run("leaving while speaking", "/chat/eva/th-main", include_str!("fixtures/voice-leaves.js"));
}

#[test]
fn spoken_work_tasks_move_between_views_without_starting_a_session() {
    run("speaking before a Work session", "/chat/eva/th-main", include_str!("fixtures/voice-launch.js"));
}

#[test]
fn speaking_in_work_leaves_the_agent_alone_and_goes_out_as_queue_or_steer() {
    run("speaking in Work", "/work/s/ws_work1", include_str!("fixtures/voice-work.js"));
}

#[test]
fn a_refusal_or_an_engine_that_is_away_writes_and_sends_nothing_by_itself() {
    run("trouble while speaking", "/chat/eva/th-main", include_str!("fixtures/voice-trouble.js"));
}

#[test]
fn a_pause_a_sleep_and_a_hidden_page_end_speaking_and_escape_can_be_taken_back() {
    run("the clock of speaking", "/chat/eva/th-main", include_str!("fixtures/voice-time.js"));
}

#[test]
fn speech_is_set_up_with_one_press_and_its_languages_are_kept() {
    run("setting speech up", "/chat/eva/th-main", include_str!("fixtures/voice-setup.js"));
}

#[test]
fn eva_asks_once_which_languages_are_spoken_and_offers_a_better_engine_for_english_once() {
    run("hearing better", "/chat/eva/th-main", include_str!("fixtures/voice-better.js"));
}

#[test]
fn a_mac_gets_a_language_only_after_a_press_and_can_stop_or_fail() {
    run("languages of the Mac", "/chat/eva/th-main", include_str!("fixtures/voice-languages.js"));
}

#[test]
fn the_mac_app_writes_words_down_first_and_eva_takes_over_but_no_word_answers_an_approval() {
    run("speaking in the Mac app", "/chat/eva/th-main", include_str!("fixtures/voice-app.js"));
}
