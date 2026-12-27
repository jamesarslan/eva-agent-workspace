#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT,
};
use eva_web::preview::PreviewServer;

#[test]
fn first_native_chat_saves_access_before_sending_and_restores_it_on_reload() {
    check_first_send(&["allow", "edits"]);
}

#[test]
fn first_native_chat_does_not_send_after_a_failed_or_stale_access_save() {
    check_first_send(&["refused", "unconfirmed", "wrong-boxes", "edited", "left"]);
}

fn check_first_send(cases: &[&str]) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping first Chat check. No headless browser installed.");
        return;
    };
    let (mut session, deadline) =
        CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for &case in cases {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/settings"),
                1280,
                800,
                false,
                "!!document.querySelector('#settings-guide-open')",
                "Settings before visiting Chat",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let script = format!(
            "{}\n({FIRST_SEND})('{case}')",
            include_str!("fixtures/message-box-common.js")
        );
        let result = session.eval_promise(&script, deadline, case).unwrap();
        assert_eq!(result, serde_json::json!("ok"), "{case}");
        if case == "allow" {
            // A new document must follow the copied link even when another chat was opened last.
            let address = session
                .eval_promise(
                    "Promise.resolve((localStorage.setItem('eva.chat.thread', 'th-morning'), location.hash))",
                    deadline,
                    "save address",
                )
                .unwrap();
            session
                .navigate_and_wait_dom_ready(
                    &format!("http://{addr}/?reopen{}", address.as_str().unwrap()),
                    deadline,
                    "reopen first chat",
                )
                .unwrap();
            session
                .wait_for_expression(
                    r#"location.hash === '#/chat/eva/' + sessionStorage.getItem('test.thread') &&
                       localStorage.getItem('eva.chat.thread') === sessionStorage.getItem('test.thread') &&
                       document.querySelector('.chat-thread')?.textContent.includes('Check the demo folder.') &&
                       document.querySelector('#chat-composer-mode.is-warning')?.dataset.value === 'everything'"#,
                    "the same saved chat and its confirmed access",
                    1280,
                    800,
                    false,
                    deadline,
                    DEFAULT_STATE_WAIT_TIMEOUT,
                )
                .unwrap();
        }
        handle.stop();
    }
}

// The first visit has no saved chat. Clicking New chat would already mark this composer as a
// new draft and miss the transition when the first character is typed.
const FIRST_SEND: &str = r###"async scenario => {
  const q = sel => document.querySelector(sel);
  const check = (ok, why) => { if (!ok) throw new Error(scenario + ": " + why); };
  const wait = boxKit.until, mode = "chat-composer-mode", original = window.fetch;
  const message = "Check the demo folder.", revised = "Check only the examples.";
  const created = [], grants = [], sent = [];
  let release, answered = false, confirmed = false;
  const pending = new Promise(resolve => { release = resolve; });
  const put = text => {
    const input = q("#chat-input");
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const enter = () => q("#chat-input").dispatchEvent(new KeyboardEvent("keydown", {
    key: "Enter", bubbles: true, cancelable: true,
  }));
  window.fetch = async (input, opts = {}) => {
    const url = new URL(input, location.href), path = url.pathname;
    check(url.origin === location.origin, "external request");
    if (opts.method === "POST") {
      if (path === "/api/dots/eva/threads") {
        const response = await original(input, opts);
        created.push((await response.clone().json()).thread.id);
        return response;
      }
      if (path === "/api/asking-off") {
        grants.push(JSON.parse(opts.body));
        await pending;
        let response;
        if (scenario === "refused") {
          response = Response.json({ code: "not_the_owner_here", error: "Access refused." }, { status: 403 });
        } else if (scenario === "unconfirmed" || scenario === "wrong-boxes") {
          const offer = await (await original("/api/asking-off/offer")).json();
          for (const box of offer.boxes) box.ticked = box.id === "deletes" && scenario !== "wrong-boxes";
          response = Response.json({ ...offer, asking_off: scenario === "wrong-boxes" });
        } else {
          response = await original(input, opts);
        }
        const state = await response.clone().json();
        confirmed = state.asking_off === true;
        answered = true;
        return response;
      }
      if (/\/chat(?:\/routed)?(?:\/stream)?$/.test(path)) {
        sent.push({ path, confirmed, body: JSON.parse(opts.body),
          access: new Headers(opts.headers).get("X-Eva-Project-Access") });
      }
    } else if (!created.length && (opts.method || "GET") === "GET") {
      if (path === "/api/dots/eva/threads") return Response.json({ threads: [] });
      if (path === "/api/dots/eva/messages") return Response.json({ messages: [], dot_id: "eva", thread_id: "" });
    }
    return original(input, opts);
  };
  try {
    location.hash = "#/chat";
    await wait(() => q("#chat-send-btn:enabled") && boxKit.agent() === "harness" &&
      boxKit.value(mode) === "smart", "fresh Native composer");
    check(!localStorage.getItem("eva.chat.thread") && !q("#chat-input").value, "started in a saved chat");
    const edits = scenario === "edits";
    await boxKit.pick(mode, edits ? "edits" : "everything");
    if (!edits) {
      await wait(() => q('#allow-all-dialog input[data-box="deletes"]'), "the warning");
      q('#allow-all-dialog input[data-box="deletes"]').click();
      check(!grants.length && boxKit.value(mode) === "smart", "granted before confirmation");
      q("#allow-all-confirm").click();
    }
    await wait(() => boxKit.value(mode) === (edits ? "edits" : "everything"), "chosen mode");
    check(!created.length && !grants.length, "saved before first send");
    put(message);
    await wait(() => q("#chat-send-btn:enabled"), "ready to send");
    enter();
    await wait(() => grants.length || sent.length, "first permission save or send");
    const id = created[0];
    check(id && created.length === 1, "expected one newly created chat");
    check(location.hash === "#/chat/eva/" + id, "the first send did not address its saved chat");
    if (!edits) {
      const grant = grants[0];
      check(grants.length === 1 && !sent.length, "sent before the permission save");
      check(grant.dot_id === "eva" && grant.thread_id === id && !grant.session_id &&
        grant.understood === true && grant.deletes === true && grant.in_my_name === false,
        "the confirmation or the two choices went to the wrong chat");
      if (scenario === "allow") enter();
      if (scenario === "edited") put(revised);
      if (scenario === "left") {
        location.hash = "#/settings";
        await wait(() => q("#settings-guide-open"), "left the chat");
      }
      release();
      await wait(() => answered, "permission response");
    }
    if (scenario === "allow" || edits) {
      await wait(() => sent.length && q("#chat-send-btn") && !q("#chat-streaming-msg"), "first answer");
      const first = sent[0];
      check(sent.length === 1 && first.path === "/api/dots/eva/chat/routed/stream" &&
        first.body.route?.agent === "harness" && first.body.chat_engine === "harness" &&
        first.body.message === message && first.body.thread_id === id, "wrong or duplicate first message");
      if (edits) {
        check(first.access === "edits", "first message lost Accept edits");
      } else {
        check(first.confirmed && boxKit.value(mode) === "everything", "sent without confirmed access");
        sessionStorage.setItem("test.thread", id);
      }
    } else {
      if (scenario === "left") {
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        check(q("#settings-guide-open"), "a late response reopened Chat");
      } else {
        await wait(() => sent.length || (q("#chat-input")?.readOnly === false &&
          q('.chat-thread [role="alert"], #chat-composer-form [role="alert"]')),
          "unsent draft with an explanation");
        check(q("#chat-input").value === (scenario === "edited" ? revised : message), "lost unsent text");
      }
      check(!sent.length, "sent on a refused or stale response");
    }
    check(created.length === 1 && grants.length === (edits ? 0 : 1), "unexpected extra chat or grant");
    return "ok";
  } finally {
    release();
    window.fetch = original;
  }
}"###;
