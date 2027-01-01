#![forbid(unsafe_code)]
//! Everyday chat: formatting, several chats at once, message actions, files and history.

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

/// Run one fixture on a fresh preview, once for each size.
fn run(name: &str, script: &str, sizes: &[(u32, u32, bool)]) {
    run_after(name, "", script, sizes);
}

/// Like `run`, with a script that the page runs before Eva's own code.
fn run_after(name: &str, before: &str, script: &str, sizes: &[(u32, u32, bool)]) {
    run_at("#/chat/eva/th-main", name, before, script, sizes);
}

fn run_at(route: &str, name: &str, before: &str, script: &str, sizes: &[(u32, u32, bool)]) {
    run_when(route, "!!document.querySelector('#chat-input')", name, before, script, sizes);
}

fn run_when(route: &str, ready: &str, name: &str, before: &str, script: &str, sizes: &[(u32, u32, bool)]) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    let script = &format!("{}\n{script}", include_str!("fixtures/message-box-common.js"));
    if !before.is_empty() {
        session
            .send_command(
                "Page.addScriptToEvaluateOnNewDocument",
                serde_json::json!({ "source": before }),
                deadline,
                name,
            )
            .unwrap();
    }
    for &(width, height, dark) in sizes {
        let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = server.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/{route}"),
                width,
                height,
                dark,
                ready,
                name,
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session.eval_promise(script, deadline, name).unwrap();
        server.stop();
        assert_eq!(result, serde_json::json!("ok"), "{name} at {width}x{height}");
    }
}

#[test]
fn chat_links_copy_the_session_id_and_follow_search_back_forward_and_drafts() {
    run_at(
        "?temporary=omit#/",
        "chat addresses",
        "",
        include_str!("fixtures/chat-links.js"),
        &[(1280, 800, false), (320, 640, true)],
    );
}

#[test]
fn a_chat_link_waits_for_sign_in_and_never_copies_the_connection_code() {
    run_when(
        &format!("?temporary=omit#pair={}&go=%23%2Fchat%2Feva%2Fth-morning", "a".repeat(32)),
        "!!document.querySelector('#signin-view:not([hidden]) #signin-pair-card:not([hidden])')",
        "protected chat link",
        r#"
        const real = window.fetch;
        window.claims = 0;
        window.reads = 0;
        window.fetch = async (input, init) => {
          const path = new URL(input.url || input, location.href).pathname;
          if (path === "/api/health") {
            const health = await (await real(input, init)).json();
            return Response.json({ ...health, bearer_auth_enforced: true });
          }
          if (path === "/api/pair/claim") {
            claims++;
            return Response.json({ token: "valid-demo-token" });
          }
          if (path.endsWith("/messages") || path.endsWith("/threads") || path === "/api/references") reads++;
          return real(input, init);
        };"#,
        r##"(async () => {
          const q = s => document.querySelector(s), wait = boxKit.until, hash = "#/chat/eva/th-morning";
          if (location.hash !== hash || claims || reads || q("#chat-link-btn")) throw Error("opened before sign-in");
          q("#signin-pair-connect").click();
          await wait(() => q("#chat-link-btn") && q('[data-message-id="2"]'), "linked chat after sign-in");
          let copied;
          Object.defineProperty(navigator, "clipboard", { value: { writeText: async text => { copied = text; } } });
          q("#chat-link-btn").click();
          q(".menu-item").click();
          await wait(() => copied, "copied chat link");
          if (claims !== 1 || !reads || copied !== location.origin + location.pathname + hash) throw Error("unsafe chat link");
          const box = q("#chat-input");
          box.value = "Only in this sign-in";
          box.dispatchEvent(new Event("input", { bubbles: true }));
          q("#chat-link-btn").click();
          q("#signout-btn").click();
          await wait(() => !q("#signin-view").hidden, "sign-out");
          if (q(".menu, #chat-link-btn, #chat-input") || location.hash !== "#/") throw Error("chat still visible");
          location.hash = hash;
          q("#signin-token").value = "valid-demo-token";
          q("#signin-submit").click();
          await wait(() => q("#chat-link-btn") && q('[data-message-id="2"]'), "linked chat after signing back in");
          if (q("#chat-input").value) throw Error("draft crossed sign-ins");
          return "ok";
        })()"##,
        &[(390, 844, false)],
    );
}

#[test]
fn answers_keep_their_line_breaks_lists_links_tasks_tables_and_code() {
    run(
        "chat formatting",
        include_str!("fixtures/chat-markdown.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn chat_and_work_chart_completed_numeric_tables_without_mixing_units() {
    run(
        "reply charts in Chat and Work",
        include_str!("fixtures/reply-charts.js"),
        &[(1280, 800, false), (390, 844, true), (320, 640, false)],
    );
}

#[test]
fn formulas_are_drawn_and_prices_variables_and_code_stay_as_they_are() {
    run(
        "chat formulas",
        include_str!("fixtures/chat-formulas.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn two_chats_answer_at_once_and_each_keeps_its_own_text() {
    run(
        "two answers",
        include_str!("fixtures/chat-two-answers.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn a_message_of_the_first_seconds_goes_by_itself_and_only_a_real_change_stops_it() {
    run_after(
        "first seconds",
        include_str!("fixtures/chat-first-seconds-daemon.js"),
        include_str!("fixtures/chat-first-seconds.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn enter_on_a_first_visit_starts_a_chat_and_never_writes_into_one_that_was_not_shown() {
    run_at(
        "#/",
        "first visit",
        include_str!("fixtures/chat-first-seconds-daemon.js"),
        include_str!("fixtures/chat-first-visit.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn a_late_safety_level_shows_the_saved_mode_without_replacing_the_chat_box() {
    run_when(
        "#/chat/eva/th-main",
        "!!window.releaseLevel && !!document.querySelector('.chat-empty')",
        "late Chat mode",
        r#"
        localStorage.setItem("eva.mode.last", "edits");
        const real = window.fetch;
        window.fetch = async (input, init) => {
          const path = new URL(input.url || input, location.href).pathname;
          if (path === "/api/local/work-level")
            await new Promise(resolve => window.releaseLevel = resolve);
          if (path === "/api/asking-off/offer") {
            const offer = await (await real(input, init)).json();
            window.offerRead = true;
            return Response.json(offer);
          }
          return real(input, init);
        };"#,
        r##"(async () => {
          const { button, until, value, open, close, card, pick } = boxKit;
          button("nav-new").click();
          await until(() => window.offerRead && !button("chat-link-btn") && document.querySelector(".chat-empty"), "new chat");
          const input = button("chat-input"), mode = "chat-composer-mode";
          input.focus();
          input.value = "Keep this draft";
          input.dispatchEvent(new Event("input", { bubbles: true }));
          input.setSelectionRange(5, 9);
          if (innerWidth <= 640) await open("chat-plus");
          const sheet = card("chat-plus");
          if (button(mode)) throw Error("mode shown before the safety level was known");
          releaseLevel();
          await until(() => value(mode) === "edits", "saved mode missing after the safety level arrived");
          if (input !== button("chat-input") || input.value !== "Keep this draft" ||
              input.selectionStart !== 5 || input.selectionEnd !== 9) throw Error("draft or selection changed");
          if (sheet) {
            if (sheet !== card("chat-plus") || !sheet.contains(document.activeElement)) throw Error("lost the open Add menu or its focus");
            await close("chat-plus");
          } else if (document.activeElement !== input) throw Error("lost the editor focus");
          await pick(mode, "ask");
          await until(() => value(mode) === "ask", "could not change the mode");
          return "ok";
        })()"##,
        &[(1280, 800, false), (390, 844, true)],
    );
}

#[test]
fn chat_never_opens_in_the_empty_chat_of_a_routine_that_waits_for_its_time() {
    run_at(
        "#/chat",
        "unused routine",
        r#"
        const real = window.fetch;
        window.readChats = [];
        window.fetch = async (input, init) => {
          const url = new URL(String(input.url || input), location.href);
          if (url.pathname.endsWith("/messages")) window.readChats.push(url.searchParams.get("thread_id") || "");
          const answer = await real(input, init);
          if ((init?.method || "GET") !== "GET") return answer;
          if (url.pathname === "/api/dots/eva/threads") {
            const body = await answer.json(), now = new Date().toISOString();
            body.threads = [{ id: "th-routine", dot_id: "eva", title: "Morning brief", created_at: now, updated_at: now, unused: true },
              ...body.threads.filter((chat) => chat.id === "th-main")];
            return new Response(JSON.stringify(body), { status: answer.status, headers: { "Content-Type": "application/json" } });
          }
          if (url.pathname === "/api/local/other-evas") {
            const body = await answer.json(), now = new Date().toISOString();
            if (body.here) body.here.rows.unshift({ kind: "chat", agent: "eva", id: "th-routine", title: "Morning brief", project: "", updated: now, said: now, state: "idle" });
            return new Response(JSON.stringify(body), { status: answer.status, headers: { "Content-Type": "application/json" } });
          }
          return answer;
        };"#,
        include_str!("fixtures/chat-unused-routine.js"),
        &[(1280, 800, false)],
    );
}

/// The checks of models and projects answer only when the page calls `endSlowChecks`.
const SLOW_CHECKS: &str = r#"
        const real = window.fetch;
        const slow = new Promise((done) => { window.endSlowChecks = done; });
        window.fetch = async (input, init) => {
          const path = new URL(String(input.url || input), location.href).pathname;
          if (path === "/api/local/lanes" || path === "/api/local/projects") await slow;
          return real(input, init);
        };"#;

#[test]
fn slow_model_and_project_checks_never_hold_back_the_chats() {
    run_after(
        "slow checks",
        SLOW_CHECKS,
        include_str!("fixtures/chat-slow-checks.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn an_open_list_of_projects_waits_for_them_and_fills_up() {
    run_after(
        "late projects",
        SLOW_CHECKS,
        include_str!("fixtures/chat-late-projects.js"),
        &[(1280, 800, false), (390, 844, true)],
    );
}

#[test]
fn a_folder_menu_opened_while_restoring_chat_moves_the_shown_chat() {
    run_when(
        "#/",
        "!!window.readChats && !!window.gotProjects && !!document.querySelector('#chat-composer-project:enabled')",
        "folder before Chat history",
        r#"
        const real = window.fetch;
        window.fetch = async (input, init) => {
          const path = new URL(input.url || input, location.href).pathname;
          if (path === "/api/dots/eva/threads")
            await new Promise(resolve => window.readChats = resolve);
          const response = await real(input, init);
          if (path === "/api/local/projects") window.gotProjects = true;
          return response;
        };"#,
        r##"(async () => {
          const folder = "chat-composer-project";
          const { button, until, entries, card, pick, value } = boxKit;
          // A redraw can already show the folders while Chat is still choosing the thread.
          await pick("chat-plus", "plan");
          await boxKit.close("chat-plus");
          button(folder).click();
          if (!card(folder)?.textContent.includes("Loading…") || entries(folder).length)
            throw Error("offered folders before knowing which chat would move");
          readChats();
          await until(() => button("chat-link-btn") && entries(folder).includes("p_notes"), "folders for the restored chat");
          if (!card(folder).contains(document.activeElement)) throw Error("lost the open folder menu");
          await pick(folder, "p_notes");
          await until(() => value(folder) === "p_notes" && !button(folder).disabled, "the folder choice was lost");
          return "ok";
        })()"##,
        &[(1280, 800, false), (390, 844, true)],
    );
}

#[test]
fn a_new_chat_pressed_while_the_page_loads_does_not_end_the_loading() {
    run_after(
        "early new chat",
        r#"
        const real = window.fetch;
        const slow = new Promise((done) => { window.endSlowStart = done; });
        window.fetch = async (input, init) => {
          if (new URL(String(input.url || input), location.href).pathname === "/api/overview") await slow;
          return real(input, init);
        };"#,
        include_str!("fixtures/chat-early-new.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn chats_are_found_by_their_words_and_a_deleted_or_archived_chat_comes_back() {
    run(
        "find, delete, archive",
        include_str!("fixtures/chat-organize.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn the_last_exchange_can_be_copied_answered_again_and_edited() {
    run(
        "answer again and edit",
        include_str!("fixtures/chat-again.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn a_question_without_an_answer_is_sent_again_with_its_files() {
    run(
        "files again",
        include_str!("fixtures/chat-files-again.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn another_chat_assistant_or_person_gets_nothing_of_the_last_one_and_drafts_stay() {
    run(
        "leave a chat",
        include_str!("fixtures/chat-leave.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn images_and_text_files_go_with_a_message_and_stay_with_their_chat() {
    run(
        "files",
        include_str!("fixtures/chat-files.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn a_video_goes_with_a_message_and_plugins_says_who_watches() {
    run(
        "video",
        include_str!("fixtures/chat-video.js"),
        &[(1280, 800, false), (390, 844, true)],
    );
}

#[test]
fn slash_opens_a_command_list_that_never_reaches_a_model() {
    run(
        "commands",
        include_str!("fixtures/chat-commands.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn a_phone_shows_the_message_box_in_one_row_and_its_lists_as_sheets() {
    run(
        "phone message box",
        include_str!("fixtures/chat-phone.js"),
        &[(390, 844, false), (320, 640, true)],
    );
}

#[test]
fn saved_project_modes_still_offer_assistants_and_recaps() {
    for old in ["build", "freeform"] {
        run_after(
            "assistant menu",
            &format!("window.oldMode = {old:?};\n{}", include_str!("fixtures/chat-project-access.js")),
            include_str!("fixtures/chat-notebook.js"),
            &[(1280, 800, false), (320, 640, true)],
        );
    }
}

#[test]
fn in_a_project_the_mode_alone_decides_what_is_sent() {
    for old in ["", "build", "freeform"] {
        run_after(
            "mode",
            &format!("window.oldMode = {old:?};\n{}", include_str!("fixtures/chat-project-access.js")),
            include_str!("fixtures/chat-mode-sends.js"),
            &[(1280, 800, false), (320, 640, true)],
        );
    }
}

#[test]
fn the_list_has_chats_and_work_with_what_waits_on_top() {
    run(
        "one list",
        include_str!("fixtures/one-list.js"),
        &[(1280, 800, false), (390, 844, true)],
    );
}

#[test]
fn sidebar_bots_open_the_right_composer_and_offer_the_available_editor() {
    run_after(
        "sidebar bots",
        include_str!("fixtures/sidebar-bots-setup.js"),
        include_str!("fixtures/sidebar-bots.js"),
        &[(1280, 800, false), (320, 740, true)],
    );
}

#[test]
fn an_empty_chat_greets_with_questions_that_fit_the_agent_and_sends_none_by_itself() {
    run_at(
        "#/chat",
        "welcome",
        include_str!("fixtures/chat-nothing-yet.js"),
        include_str!("fixtures/chat-welcome.js"),
        &[(1280, 800, false), (390, 844, true), (320, 640, false)],
    );
}

#[test]
fn a_chat_queues_messages_while_answering_and_answers_a_waiting_card_only_with_later_words() {
    run(
        "chat queue and card answer",
        include_str!("fixtures/chat-queue-and-card-answer.js"),
        &[(1280, 800, false), (320, 640, false)],
    );
}

#[test]
fn a_question_card_and_needs_you_show_the_plain_deed_full_command_and_reason() {
    run(
        "plain question card",
        include_str!("fixtures/question-card-plain.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn on_a_phone_question_buttons_are_tall_enough_and_only_allow_once_is_strong() {
    run(
        "phone question buttons",
        include_str!("fixtures/phone-question-buttons.js"),
        &[(390, 844, false), (390, 844, true)],
    );
}

#[test]
fn search_finds_existing_pages_by_the_owners_words() {
    run(
        "search owner words",
        include_str!("fixtures/search-owner-words.js"),
        &[(1280, 800, false)],
    );
}

#[test]
fn long_pasted_messages_keep_their_spacing_caret_and_scroll_position() {
    run(
        "long draft",
        include_str!("fixtures/chat-composer-scroll.js"),
        &[(1280, 800, false), (390, 844, true)],
    );
}
