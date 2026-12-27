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

#[test]
fn pointing_at_new_chat_on_another_computer_does_not_open_options() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping the new chat pointer check. No headless browser installed.");
        return;
    };
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for (width, height, dark) in [(1800, 1043, false), (320, 640, true)] {
        let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = server.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).unwrap();
        session.open_and_wait(&format!("http://{addr}/#/settings"), width, height, dark,
            "!!document.querySelector('#settings-guide-open')", "settings", DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        // Aim before entering the row. A DOM click would follow a button that moved.
        let point = session.eval_promise(r##"(async () => {
            await (await import("/ui/other-evas.js")).ask("gpu-box");
            if (document.body.dataset.rail === "away") document.querySelector("#chat-threads-btn").click();
            const add = document.querySelector('[aria-label="New chat on gpu-box"]');
            add.scrollIntoView({block: "center", behavior: "instant"});
            const {left, top, width, height} = add.getBoundingClientRect();
            return {x: left + width / 2, y: top + height / 2, hash: add.hash};
        })()"##, deadline, "find New chat").unwrap();
        for action in ["mouseMoved", "mousePressed", "mouseReleased"] {
            let mut event = serde_json::json!({"type": action, "x": point["x"], "y": point["y"]});
            if action != "mouseMoved" {
                event["button"] = "left".into();
                event["clickCount"] = 1.into();
            }
            session.send_command("Input.dispatchMouseEvent", event, deadline, action).unwrap();
        }
        let target = session.wait_for_expression(
            "document.querySelector('#there-input, .menu-item') && location.hash",
            "new chat destination", width, height, dark, deadline, DEFAULT_STATE_WAIT_TIMEOUT,
        ).unwrap();
        server.stop();
        assert_eq!(target, point["hash"], "New chat moved under the pointer at {width}x{height}");
    }
}
