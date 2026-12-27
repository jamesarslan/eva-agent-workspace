// Last change in Work: placement at turn_end (after sources/cards, before next steps),
// tail-loading guard, no turn_end fallback, live status {"state":"files"}, unknown status ignored,
// busy disabled buttons, two windows, and non-Eva harnesses ask nothing.
(async () => {
  const q = (s, root = document) => root.querySelector(s);
  const all = (s, root = document) => [...root.querySelectorAll(s)];
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = boxKit.until;
  const noSideways = (where) => {
    check(document.documentElement.scrollWidth <= window.innerWidth + 1,
      where + ": page scrolls sideways (" + document.documentElement.scrollWidth + " > " + window.innerWidth + ")");
  };
  const checkPhoneHeight = (where) => {
    if (window.innerWidth >= 768) return;
    for (const btn of all(".last-change .btn")) {
      const h = btn.getBoundingClientRect().height;
      check(h >= 43.5, where + ": button '" + btn.textContent.trim() + "' is " + h + "px (< 44px)");
    }
  };

  const realFetch = window.fetch.bind(window);
  let changeCalls = [];
  let customRoutes = null;

  window.fetch = async (input, init = {}) => {
    const url = new URL(typeof input === "string" ? input : input.url, location.href);
    const method = (init.method || "GET").toUpperCase();
    if (url.pathname.endsWith("/change")) {
      changeCalls.push({ path: url.pathname, search: url.search });
    }
    if (customRoutes) {
      const hit = await customRoutes(url, method, init);
      if (hit) return hit;
    }
    return realFetch(input, init);
  };

  try {
    // 1. Demo Eva Native Work session (ws_eva1): full flow against real preview stand-in.
    location.hash = "#/work/s/ws_eva1";
    await wait(() => q(".last-change .last-change-line"), "ws_eva1 last-change rendered");
    const lineText = q(".last-change-line").textContent.replace(/\s+/g, " ").trim();
    check(lineText.includes("Done · 3 files, +3 \u22125 lines") && lineText.includes("tests passed"),
      "ws_eva1 line: " + lineText);
    check(q(".last-change-ok")?.getAttribute("title") === "python3 -m pytest -q — 6 passed", "tests.line title");
    check(changeCalls.every((c) => !c.search.includes("lines=true")), "no lines=true before See change");
    checkPhoneHeight("work initial");
    noSideways("work initial");

    // See change opens diff with gap row between answer and line.
    q("#last-change-see").click();
    await wait(() => q(".last-change-diff .last-change-gap"), "work diff opened with gap");
    check(q("#last-change-see").textContent.trim() === "Hide change", "Hide change label");
    noSideways("work diff");

    // Undo -> confirm box -> Undo it -> Redo.
    q("#last-change-undo").click();
    await wait(() => q(".last-change-box"), "work confirm box");
    check(q(".last-change-box").getAttribute("role") === "group", "group role");
    check(document.activeElement === q("#last-change-confirm"), "focus inside box");
    q("#last-change-confirm").click();
    await wait(() => q("#last-change-redo"), "work Redo after Undo it");
    check(q(".last-change-line").textContent.includes("Undone · 2 files are as before, 1 stays as it is"), "work Undone line");
    check(q(".last-change-stayed")?.textContent.includes("notes.txt changed since then, so it stays as it is."),
      "work stayed file named below");
    check(document.activeElement === q("#last-change-redo"), "focus on Redo");
    q("#last-change-redo").click();
    await wait(() => q("#last-change-undo"), "work Undo back after Redo");
    check(document.activeElement === q("#last-change-undo"), "focus on Undo");

    // 2. Other engines in Work (claude, omp) ask NOTHING.
    changeCalls = [];
    location.hash = "#/work/s/ws_demo2";
    await wait(() => q(".work-timeline .work-assistant-msg"), "ws_demo2 loaded");
    await new Promise((r) => setTimeout(r, 80));
    check(changeCalls.length === 0 && !q(".last-change"), "claude session must not ask /change");

    location.hash = "#/work/s/ws_work1";
    await wait(() => q(".work-timeline .work-user-msg"), "ws_work1 loaded");
    await new Promise((r) => setTimeout(r, 80));
    check(changeCalls.length === 0 && !q(".last-change"), "omp session must not ask /change");

    // 3. Placement in buildTimelineBlocks, unknown status ignored, live status {"state":"files"},
    //    busy state, two windows, tail guard, and no turn_end fallback.
    const enc = new TextEncoder();
    let sseController = null;
    const session = {
      id: "ws_lc_live",
      title: "Live change check",
      harness: "eva",
      trust_mode: "experienced_engineer",
      project_id: "p_web",
      project_name: "web-app",
      status: "idle",
      live: true,
      preset: "lane:free",
      current_model: "demo",
    };
    let events = [
      { session_id: session.id, seq: 1, kind: "session_status", payload: { status: "starting" } },
      { session_id: session.id, seq: 2, kind: "session_status", payload: { status: "idle" } },
      { session_id: session.id, seq: 3, kind: "user_message", payload: { mode: "send", message: "Update shop.py" } },
      { session_id: session.id, seq: 4, kind: "assistant_text", payload: { text: "Updated shop.py." } },
      { session_id: session.id, seq: 5, kind: "status", payload: { state: "sources", text: "1 source", pages: [{ title: "Shop docs", url: "https://example.com" }] } },
      { session_id: session.id, seq: 6, kind: "card", payload: { kind: "info", text: "Card note checked." } },
      { session_id: session.id, seq: 7, kind: "status", payload: { state: "mystery_future_event", text: "Must stay invisible" } },
      { session_id: session.id, seq: 8, kind: "turn_end", payload: { status: "completed" } },
      { session_id: session.id, seq: 9, kind: "status", payload: { state: "next_steps", steps: ["Run benchmarks"] } },
      { session_id: session.id, seq: 10, kind: "session_status", payload: { status: "idle" } },
    ];
    let liveChange = {
      id: "chg-live-1",
      answer: "2",
      undone: false,
      files: [{
        path: "shop.py",
        added: 2,
        removed: 2,
        rows: [
          { sign: "-", line: 1, text: "old" },
          { sign: "+", line: 1, text: "new" },
        ],
      }],
      more_files: 0,
      added: 2,
      removed: 2,
      tests: { passed: true, line: "pytest ok" },
    };

    customRoutes = async (url, method, init) => {
      if (url.pathname === "/api/local/work-sessions/ws_lc_live" && method === "GET") {
        return Response.json({
          session,
          events,
          events_first_seq: events[0]?.seq || 1,
          events_last_seq: events.at(-1)?.seq || 1,
          events_has_more_before: false,
          pending_approvals: [],
          pending_questions: [],
          queue: [],
          todos: [],
        });
      }
      if (url.pathname === "/api/local/work-sessions/ws_lc_live/events" && method === "GET") {
        return new Response(
          new ReadableStream({
            start(c) {
              sseController = c;
              init.signal?.addEventListener("abort", () => { try { c.close(); } catch {} }, { once: true });
            },
          }),
          { headers: { "Content-Type": "text/event-stream" } },
        );
      }
      if (url.pathname === "/api/local/work-sessions/ws_lc_live/change" && method === "GET") {
        const ch = liveChange ? structuredClone(liveChange) : null;
        if (ch && url.searchParams.get("lines") !== "true") ch.files.forEach((f) => delete f.rows);
        return Response.json({ change: ch });
      }
      if (url.pathname === "/api/local/work-sessions/ws_lc_live/undo" && method === "POST") {
        return Response.json({ code: "busy", error: "Wait until Eva finishes this step." }, { status: 409 });
      }
      return null;
    };

    const pushSse = (ev) => {
      events.push(ev);
      sseController.enqueue(enc.encode("event: " + ev.kind + "\ndata: " + JSON.stringify(ev) + "\n\n"));
    };

    location.hash = "#/work/s/ws_lc_live";
    await wait(() => q(".last-change .last-change-line") && sseController, "live work session ready");

    // Verify unknown status event shows nothing.
    check(!q(".work-timeline").textContent.includes("Must stay invisible"), "unknown status event must show nothing");

    // Verify placement: AFTER sources and card, BEFORE next steps.
    const timeline = q(".work-timeline");
    const sourcesEl = q(".work-sources", timeline);
    const cardEl = q('.work-milestone[data-note="info"]', timeline);
    const lcEl = q(".last-change", timeline);
    const nextEl = q(".next-steps", timeline);
    check(sourcesEl && cardEl && lcEl && nextEl, "sources, card, last-change, and next-steps all present");
    check(sourcesEl.compareDocumentPosition(lcEl) & Node.DOCUMENT_POSITION_FOLLOWING, "last-change after sources");
    check(cardEl.compareDocumentPosition(lcEl) & Node.DOCUMENT_POSITION_FOLLOWING, "last-change after card");
    check(lcEl.compareDocumentPosition(nextEl) & Node.DOCUMENT_POSITION_FOLLOWING, "last-change before next steps");

    // 409 shows sentence in place.
    q("#last-change-undo").click();
    await wait(() => q('.last-change [role="status"]')?.textContent.includes("Wait until Eva finishes this step."),
      "work 409 sentence");

    // Open diff, then receive SSE status {"state":"files"} with updated change -> refreshes in place, keeps node.
    q("#last-change-see").click();
    await wait(() => q(".last-change-diff .last-change-row"), "live diff open");
    const sameNode = q(".last-change");
    liveChange = { ...liveChange, undone: true };
    pushSse({ session_id: session.id, seq: 11, kind: "status", payload: { state: "files" } });
    await wait(() => q("#last-change-redo"), "status files event refreshed change");
    check(q(".last-change") === sameNode, "renderTimeline keeps the same node (constant signature)");
    check(q(".last-change-diff"), "open diff stayed open across timeline redraw");

    // Busy session disables buttons with title "Eva is at work here.".
    pushSse({ session_id: session.id, seq: 12, kind: "session_status", payload: { status: "running" } });
    await wait(() => q("#last-change-redo")?.disabled, "buttons disabled while Work session runs");
    for (const btn of all(".last-change .btn")) {
      check(btn.disabled && btn.getAttribute("title") === "Eva is at work here.", "busy button title");
    }
    pushSse({ session_id: session.id, seq: 13, kind: "session_status", payload: { status: "idle" } });
    await wait(() => !q("#last-change-redo")?.disabled, "buttons enabled when idle again");

    // Two windows: state changes behind the page, then focus refreshes.
    liveChange = { ...liveChange, undone: false };
    window.dispatchEvent(new Event("focus"));
    await wait(() => q("#last-change-undo"), "work focus refreshed from second window");

    // Tail guard: when loaded events start AFTER answer+1 (e.g. seq 20 > 2+1), show nowhere.
    events = [
      { session_id: session.id, seq: 20, kind: "user_message", payload: { mode: "send", message: "Later turn" } },
      { session_id: session.id, seq: 21, kind: "assistant_text", payload: { text: "Later reply." } },
      { session_id: session.id, seq: 22, kind: "turn_end", payload: { status: "completed" } },
    ];
    location.hash = "#/work";
    await wait(() => !q(".work-timeline"), "left work session");
    location.hash = "#/work/s/ws_lc_live";
    await wait(() => q(".work-timeline .work-assistant-msg"), "reopened tail-only session");
    await new Promise((r) => setTimeout(r, 120));
    check(!q(".last-change"), "tail without seq answer+1 must show last-change nowhere");

    // Turn without turn_end (failed): placed at the end of that turn with "Not finished".
    events = [
      { session_id: session.id, seq: 2, kind: "session_status", payload: { status: "idle" } },
      { session_id: session.id, seq: 3, kind: "user_message", payload: { mode: "send", message: "Try fix" } },
      { session_id: session.id, seq: 4, kind: "assistant_text", payload: { text: "Started editing." } },
      { session_id: session.id, seq: 5, kind: "session_status", payload: { status: "failed" } },
    ];
    session.status = "failed";
    session.live = false;
    location.hash = "#/work";
    await wait(() => !q(".work-timeline"), "left again");
    location.hash = "#/work/s/ws_lc_live";
    await wait(() => q(".last-change .last-change-line"), "turn without turn_end rendered");
    check(q(".last-change-line").textContent.includes("Not finished"),
      "failed turn without turn_end: " + q(".last-change-line").textContent);

    // Stopped turn (turn_end status aborted): first word "Stopped".
    events = [
      { session_id: session.id, seq: 2, kind: "session_status", payload: { status: "idle" } },
      { session_id: session.id, seq: 3, kind: "user_message", payload: { mode: "send", message: "Stop halfway" } },
      { session_id: session.id, seq: 4, kind: "assistant_text", payload: { text: "Partial work." } },
      { session_id: session.id, seq: 5, kind: "turn_end", payload: { status: "aborted" } },
    ];
    session.status = "idle";
    session.live = true;
    location.hash = "#/work";
    await wait(() => !q(".work-timeline"), "left for stopped check");
    location.hash = "#/work/s/ws_lc_live";
    await wait(() => q(".last-change .last-change-line"), "stopped work turn rendered");
    check(q(".last-change-line").textContent.includes("Stopped"),
      "stopped work turn: " + q(".last-change-line").textContent);

    // 4. Preview server checks on ws_eva1: working then free, missed, and Redo with a file that stayed across reload.
    customRoutes = null;
    const setWorkPreview = async (payload) => {
      const r = await realFetch("/api/preview/changes", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ key: "work:ws_eva1", ...payload }),
      });
      check(r.ok, "setWorkPreview failed: " + r.status);
    };
    await setWorkPreview({
      working_polls: 1,
      redo_stays: { "shop.py": "changed since then, so it stays as it is." },
      change: {
        id: "chg-w-reload",
        answer: "2",
        undone: false,
        total: 1,
        missed: ["A binary file was not kept."],
        files: [{ path: "shop.py", added: 2, removed: 2 }],
        more_files: 0,
        added: 2,
        removed: 2,
        tests: { passed: true },
      },
      undo_files: [{ path: "shop.py", added: 2, removed: 2 }],
    });
    location.hash = "#/work";
    await wait(() => !q(".work-timeline"), "left work before working poll check");
    const beforeWorkGet = changeCalls.length;
    location.hash = "#/work/s/ws_eva1";
    await wait(() => q(".work-timeline .work-assistant-msg") && changeCalls.length > beforeWorkGet, "ws_eva1 timeline and first /change GET");
    await wait(() => !q(".last-change:not([hidden]) .last-change-line"), "work working card stays hidden");
    await new Promise((r) => setTimeout(r, 250));
    check(!q(".last-change:not([hidden]) .last-change-line"), "work working card stayed hidden before poll");
    await wait(() => q(".last-change:not([hidden]) .last-change-line"), "work polled until free");
    check(q(".last-change-missed")?.textContent.includes("A binary file was not kept."), "work missed shown");

    q("#last-change-undo").click();
    await wait(() => q("#last-change-confirm"), "work undo confirm");
    q("#last-change-confirm").click();
    await wait(() => q("#last-change-redo"), "work undone");
    q("#last-change-redo").click();
    await wait(() => q("#last-change-undo"), "work redone");
    await wait(() => q(".last-change-stayed")?.textContent.includes("shop.py changed since then, so it stays as it is."),
      "work redo stayed file shown");
    // Reload session and confirm the stayed file after Redo persists in Work.
    location.hash = "#/work";
    await wait(() => !q(".work-timeline"), "left work before reload");
    location.hash = "#/work/s/ws_eva1";
    await wait(() => q(".last-change-stayed")?.textContent.includes("shop.py changed since then, so it stays as it is."),
      "work redo stayed file persists after reload");

    return "ok";
  } catch (err) {
    return (err && err.stack ? err.stack : String(err)) + "\n" + location.href;
  } finally {
    window.fetch = realFetch;
  }
})();
