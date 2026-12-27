#![forbid(unsafe_code)]
//! Last file change summary, inline diff, and Undo/Redo in Chat and Work.

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT,
};
use eva_web::preview::PreviewServer;

fn check_viewports(script: &str, task: &str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let script = &format!("{}\n{script}", include_str!("fixtures/message-box-common.js"));
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 640, false)] {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/settings"),
                width,
                height,
                dark,
                "!!document.querySelector('#settings-guide-open')",
                "Settings before visiting conversation",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session.eval_promise(script, deadline, task);
        handle.stop();
        assert_eq!(
            result.unwrap(),
            serde_json::json!("ok"),
            "{task} at {width}x{height} (dark={dark})"
        );
    }
}

#[test]
fn chat_shows_last_change_diff_undo_redo_conflicts_and_placement() {
    check_viewports(include_str!("fixtures/last-change-chat.js"), "last change in Chat");
}

#[test]
fn work_shows_last_change_placement_live_files_event_and_skips_other_harnesses() {
    check_viewports(include_str!("fixtures/last-change-work.js"), "last change in Work");
}

#[test]
fn step_summary_unchecked_marks_and_pair_messages_are_truthful() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping truthful marks test. No headless browser installed.");
        return;
    };
    let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    let addr = handle.addr();
    wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    session
        .open_and_wait(
            &format!("http://{addr}/#/settings"),
            1280,
            800,
            false,
            "!!document.querySelector('#settings-guide-open')",
            "Settings before checks",
            DEFAULT_STATE_WAIT_TIMEOUT,
        )
        .unwrap();
    let script = r##"(async () => {
      const check = (ok, why) => { if (!ok) throw new Error(why); };
      const q = (s, root = document) => root.querySelector(s);
      const wait = async (fn, why) => {
        const end = performance.now() + 5000;
        while (!fn()) {
          check(performance.now() < end, why);
          await new Promise((r) => setTimeout(r, 25));
        }
        return fn();
      };

      // Repair 6: summarizeToolsUsed counts edits/commands honestly and marks failed steps as failed.
      const { summarizeToolsUsed } = await import("/ui/view-chat.js");
      check(summarizeToolsUsed([{ name: "edit_file", summary: "Edited a.py", failed: false }]) === "1 edit",
        "single edit: " + summarizeToolsUsed([{ name: "edit_file", summary: "Edited a.py", failed: false }]));
      check(summarizeToolsUsed([
        { name: "edit_file", summary: "Edited a.py", failed: false },
        { name: "write_file", summary: "Wrote b.py", failed: false },
      ]) === "2 edits", "two edits");
      check(summarizeToolsUsed([{ name: "run_command", summary: "Ran pytest", failed: false }]) === "1 command",
        "single command");
      check(summarizeToolsUsed([{ name: "read_file", summary: "Read a.py", failed: false }]) === "Read 1 file",
        "read file");
      check(summarizeToolsUsed([{ name: "list_dir", summary: "Listed missing/", failed: true }]) === "1 step failed",
        "failed list_dir: " + summarizeToolsUsed([{ name: "list_dir", summary: "Listed missing/", failed: true }]));
      check(summarizeToolsUsed([
        { name: "list_dir", summary: "Listed missing/", failed: true },
        { name: "run_command", summary: "Ran cargo test", failed: true },
      ]) === "2 steps failed", "two failed steps");
      check(summarizeToolsUsed([
        { name: "list_dir", summary: "Listed .", failed: false },
        { name: "run_command", summary: "You said no to: ls -la", failed: true },
      ]) === "Listed 1 folder, 1 step not run", "declined stays step not run");

      // Repair 8: pairLinkIncomplete / pairRefusalMessage contain no literal backticks.
      const { pairLinkIncomplete, pairRefusalMessage } = await import("/ui/app.js");
      for (const host of ["127.0.0.1", "localhost", "eva.example.com"]) {
        const inc = pairLinkIncomplete(host);
        check(!inc.includes("`") && (inc.includes("eva open") || inc.includes("eva connect")), "incomplete: " + inc);
        for (const status of [410, 403, 429, 500]) {
          const msg = pairRefusalMessage({ status }, host);
          check(!msg.includes("`"), "backtick in refusal (" + status + ", " + host + "): " + msg);
        }
      }

      // Repair 7a: setup-steps.js firstRun uses neutral mark (no green .ok, still not counted as open).
      const realFetch = window.fetch.bind(window);
      window.fetch = async (input, init) => {
        const url = new URL(typeof input === "string" ? input : input.url, location.href);
        if (url.pathname === "/api/agents/setup") {
          return Response.json({
            has_chrome: false,
            agents: { eva: { name: "Eva", revision: 1, signing_in: false, missing: "", steps: [] } },
            routines: {
              rt_1: {
                name: "Daily check",
                agent: "eva",
                enabled: true,
                missing: "",
                last: { outcome: "done" },
                steps: [{ kind: "first_run", what: "", state: "done", changed: "2026-12-24T08:00:00Z" }],
              },
            },
          });
        }
        if (url.pathname === "/api/today/details") {
          return Response.json({
            proofs: [],
            custom_routines_enabled: true,
            routines: [
              { id: "rt_on", name: "Finished unchecked", enabled: true, next_run_at: "2026-12-25T08:00:00Z", last_run: { outcome: "done" } },
              { id: "rt_run", name: "Running now", enabled: true, next_run_at: "2026-12-25T09:00:00Z", last_run: { outcome: "running" } },
            ],
          });
        }
        return realFetch(input, init);
      };
      try {
        const { setupList, refreshSetups } = await import("/ui/setup-steps.js");
        const box = setupList("eva", "rt_1", "Setup");
        document.body.append(box);
        await refreshSetups(true);
        await wait(() => box.textContent.includes("It ran, not checked"), "setupList rendered");
        const li = q("ol.setup-steps li", box);
        check(li && !li.classList.contains("ok") && li.classList.contains("ran"),
          "firstRun must use neutral .ran, not green .ok: " + li?.className);
        check(q("details summary", box)?.textContent.includes("· done"),
          "ran step must not count as open: " + q("details summary", box)?.textContent);
        box.remove();

        // Repair 7b: view-today.js routineRows gives "On" tone "quiet", "Running" tone "ok".
        location.hash = "#/today";
        const tab = await wait(() => [...document.querySelectorAll(".td-tabs button")].find((b) => b.textContent === "Routines"), "Today Routines tab");
        tab.click();
        await wait(() => q('[data-item="routine-rt_on"]') && q('[data-item="routine-rt_run"]'), "Today routine rows");
        const onTag = q('[data-item="routine-rt_on"] .td-tag');
        const runTag = q('[data-item="routine-rt_run"] .td-tag');
        check(onTag && onTag.textContent === "On" && onTag.classList.contains("td-quiet") && !onTag.classList.contains("td-ok"),
          "On tag must be quiet: " + onTag?.className);
        check(runTag && runTag.textContent === "Running" && runTag.classList.contains("td-ok"),
          "Running tag must stay ok: " + runTag?.className);
      } finally {
        window.fetch = realFetch;
      }
      return "ok";
    })()"##;
    let res = session.eval_promise(script, deadline, "truthful marks");
    handle.stop();
    assert_eq!(res.unwrap(), serde_json::json!("ok"));
}

/// Captures light, dark, and phone screenshots of the Undo UI when `EVA_WEB_SHOTS_DIR` is set.
#[test]
fn last_change_pictures_when_asked() {
    let Ok(dir) = std::env::var("EVA_WEB_SHOTS_DIR") else {
        return;
    };
    let Some(browser) = find_headless_browser() else {
        panic!("EVA_WEB_SHOTS_DIR set but no headless browser installed");
    };
    std::fs::create_dir_all(&dir).expect("create shots dir");
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");

    let cases: &[(&str, &str, u32, u32, bool, &str)] = &[
        ("chat-done-light.png", "#/", 1280, 800, false, "chat-done"),
        ("chat-undo-light.png", "#/", 1280, 800, false, "chat-undo"),
        ("chat-undo-dark.png", "#/", 1280, 800, true, "chat-undo"),
        ("chat-phone-390-light.png", "#/", 390, 844, false, "chat-done"),
        ("chat-phone-390-dark.png", "#/", 390, 844, true, "chat-undo"),
        ("work-undo-light.png", "#/work/s/ws_eva1", 1280, 800, false, "work-undo"),
        ("work-undo-dark.png", "#/work/s/ws_eva1", 1280, 800, true, "work-undo"),
    ];

    for &(file, route, width, height, dark, mode) in cases {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let ready_expr = if route.starts_with("#/work") {
            "!!document.querySelector('.last-change .last-change-line')"
        } else {
            "!!document.querySelector('#chat-input')"
        };
        session
            .open_and_wait(
                &format!("http://{addr}/{route}"),
                width,
                height,
                dark,
                ready_expr,
                file,
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let prep = format!(
            r##"{}
(async () => {{
  const q = (s) => document.querySelector(s);
  const wait = boxKit.until;
  if ("{mode}".startsWith("chat")) {{
    const row = () => q('#one-list [data-chat-title="Morning check-in"] .chat-thread-item');
    await wait(row, "the chat in the list");
    row().click();
    await wait(() => q(".last-change .last-change-line"), "chat last-change");
  }}
  if ("{mode}".endsWith("undo")) {{
    q("#last-change-see").click();
    await wait(() => q(".last-change-diff .last-change-row"), "diff");
    q("#last-change-undo").click();
    await wait(() => q(".last-change-box"), "undo box");
  }}
  q(".last-change")?.scrollIntoView({{ block: "center" }});
  await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  return "ok";
}})()"##,
            include_str!("fixtures/message-box-common.js")
        );
        assert_eq!(session.eval_promise(&prep, deadline, file).unwrap(), serde_json::json!("ok"));
        let png = session.capture_png(deadline, file).unwrap();
        let out = std::path::Path::new(&dir).join(file);
        std::fs::write(&out, png).expect("write screenshot");
        eprintln!("wrote {}", out.display());
        handle.stop();
    }
}
