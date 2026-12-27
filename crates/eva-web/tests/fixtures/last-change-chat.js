// Last change summary, inline diff, Undo/Redo, conflicts, two windows, and placement in Chat.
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
  const openThread = async (title) => {
    if (window.innerWidth <= 860 && document.body.dataset.rail !== "over") q("#chat-threads-btn").click();
    const row = () => q(`#one-list [data-chat-title="${title}"] .chat-thread-item`);
    await wait(() => row()?.checkVisibility(), "chat in the list: " + title);
    row().click();
  };

  const realFetch = window.fetch.bind(window);
  let changeCalls = [];
  let undoCalls = [];
  let customRoutes = null;

  window.fetch = async (input, init = {}) => {
    const url = new URL(typeof input === "string" ? input : input.url, location.href);
    const method = (init.method || "GET").toUpperCase();
    if (url.pathname.endsWith("/change")) {
      changeCalls.push({ path: url.pathname, search: url.search });
    }
    if (url.pathname.endsWith("/undo")) {
      undoCalls.push({ path: url.pathname, body: init.body ? JSON.parse(init.body) : null });
    }
    if (customRoutes) {
      const hit = await customRoutes(url, method, init);
      if (hit) return hit;
    }
    return realFetch(input, init);
  };

  try {
    // 1. Open Chat and select demo Eva Native chat (th-morning).
    location.hash = "#/";
    await wait(() => q("#chat-input"), "chat ready");
    await openThread("Morning check-in");
    await wait(() => q(".last-change .last-change-line"), "demo last-change rendered");

    // Verify placement: inside assistant article with turn-morning-1, before .chat-msg-actions.
    const article = q('.chat-msg.is-assistant[data-message-id="2"]');
    const lc = q(".last-change", article);
    const actions = q(".chat-msg-actions", article);
    check(lc && actions, "last-change and copy row in assistant article");
    check(lc.compareDocumentPosition(actions) & Node.DOCUMENT_POSITION_FOLLOWING,
      "last-change must come before the copy buttons row");

    // Verify summary line, ok colour, tests.line title, and no lines=true fetched yet.
    const lineText = q(".last-change-line", lc).textContent.replace(/\s+/g, " ").trim();
    check(lineText.includes("Done · 3 files, +3 \u22125 lines") && lineText.includes("tests passed"),
      "unexpected status line: " + lineText);
    const okSpan = q(".last-change-ok", lc);
    check(okSpan && okSpan.getAttribute("title") === "python3 -m pytest -q — 6 passed",
      "tests.line title missing: " + okSpan?.getAttribute("title"));
    check(changeCalls.every((c) => !c.search.includes("lines=true")),
      "lines=true must not load before See change is pressed");
    check(q("#last-change-see", lc)?.getAttribute("aria-expanded") === "false", "aria-expanded false");
    checkPhoneHeight("initial");
    noSideways("initial");

    // 2. Press See change: loads ?lines=true, opens diff between answer and line, gap row present.
    q("#last-change-see", lc).click();
    await wait(() => q(".last-change-diff .last-change-row", lc), "diff rows loaded");
    check(changeCalls.some((c) => c.search.includes("lines=true")), "See change must request lines=true");
    check(q("#last-change-see", lc).textContent.trim() === "Hide change", "button says Hide change");
    check(q("#last-change-see", lc).getAttribute("aria-expanded") === "true", "aria-expanded true");
    check(document.activeElement === q("#last-change-see", lc), "focus kept on Hide change");
    const diffEl = q(".last-change-diff", lc);
    const statusLineEl = q(".last-change-line", lc);
    check(diffEl.compareDocumentPosition(statusLineEl) & Node.DOCUMENT_POSITION_FOLLOWING,
      "diff must be between the answer and the status line");
    check(q(".last-change-gap", diffEl), "gap row missing between non-contiguous hunks");
    check(q('.last-change-row.is-del[data-sign="-"]', diffEl)?.textContent.includes("\u2212"), "removed row sign");
    check(q('.last-change-row.is-add[data-sign="+"]', diffEl)?.textContent.includes("+"), "added row sign");
    check(diffEl.textContent.includes("old.log") && diffEl.textContent.includes("deleted") &&
      diffEl.textContent.includes("Deleted by a command."), "deleted file tag & note");
    noSideways("diff open");

    // 3. Press Undo: look:true box opens, focus moves into box, survives rebuilt thread.
    q("#last-change-undo", lc).click();
    await wait(() => q(".last-change-box", lc), "Undo confirmation box");
    const box = q(".last-change-box", lc);
    check(box.getAttribute("role") === "group" && box.getAttribute("aria-label") === "Undo this change?",
      "box role and label");
    const boxText = box.textContent;
    check(boxText.includes("shop.py gets its 2 old lines back."), "shop.py sentence: " + boxText);
    check(boxText.includes("notes.txt changed since then, so it stays as it is."), "stays sentence: " + boxText);
    check(boxText.includes("old.log comes back."), "deleted_by_command sentence: " + boxText);
    check(
      boxText.includes("Eva also ran: python3 -m pytest -q. If that did more than change these files, it stays."),
      "commands sentence: " + boxText,
    );
    check(boxText.includes("You can put it back with Redo."), "redo footer missing: " + boxText);
    check(!/will fail/i.test(boxText), "must never say tests will fail: " + boxText);
    check(document.activeElement === q("#last-change-confirm", box), "focus must move into the box");
    checkPhoneHeight("confirm box");
    noSideways("confirm box");

    // Rebuild the thread while the confirmation box and diff are open.
    const more = q("#one-list [data-key='fold listProjects']");
    for (const time of ["first", "second"]) {
      more.click();
      await new Promise((r) => setTimeout(r, 40));
      check(q(".last-change-box") && q(".last-change-diff"), "open box and diff must survive the " + time + " change of the list");
    }

    // Keep the change closes box and returns focus to Undo.
    q("#last-change-keep").click();
    await wait(() => !q(".last-change-box") && q("#last-change-undo"), "box closed");
    check(document.activeElement === q("#last-change-undo"), "focus returns to Undo after Keep the change");

    // 4. Double click Undo it sends ONE request; shows Undone + stayed files + Redo; Redo works at once.
    q("#last-change-undo").click();
    await wait(() => q("#last-change-confirm"), "confirm ready");
    undoCalls = [];
    let releaseUndo;
    customRoutes = async (url, method, init) => {
      if (url.pathname.endsWith("/undo") && method === "POST") {
        await new Promise((r) => { releaseUndo = r; });
        customRoutes = null;
        return realFetch(url.toString(), init);
      }
      return null;
    };
    const confirmBtn = q("#last-change-confirm");
    confirmBtn.click();
    confirmBtn.click();
    await wait(() => releaseUndo, "undo request started");
    check(undoCalls.length === 1, "double click sent " + undoCalls.length + " requests");
    check(undoCalls[0].body.change === "chg-chat-1" && !undoCalls[0].body.look && !undoCalls[0].body.redo,
      "undo payload: " + JSON.stringify(undoCalls[0].body));
    releaseUndo();
    await wait(() => q("#last-change-redo"), "Redo button after undo");
    const undoneLine = q(".last-change-line").textContent.replace(/\s+/g, " ").trim();
    check(undoneLine.includes("Undone · 2 files are as before, 1 stays as it is") && !undoneLine.includes("tests"),
      "undone line: " + undoneLine);
    check(q(".last-change-stayed")?.textContent.includes("notes.txt changed since then, so it stays as it is."),
      "stayed file listed below Undone");
    check(q('.last-change [role="status"]')?.textContent.includes("Undone"), "role=status announces undo");
    check(document.activeElement === q("#last-change-redo"), "focus moves to Redo");

    // Redo asks nothing and sends {change: id, redo: true}.
    undoCalls = [];
    q("#last-change-redo").click();
    await wait(() => q("#last-change-undo"), "Undo button back after Redo");
    check(undoCalls.length === 1 && undoCalls[0].body.change === "chg-chat-1" && undoCalls[0].body.redo === true,
      "redo payload: " + JSON.stringify(undoCalls));
    check(!q(".last-change-box") && !q(".last-change-stayed"), "no confirmation box on Redo, stayed cleared");
    check(document.activeElement === q("#last-change-undo"), "focus returns to Undo after Redo");

    // 5. Two windows: state changed behind the page, then window focus updates it.
    await realFetch("/api/dots/eva/threads/th-morning/undo", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ change: "chg-chat-1" }),
    });
    window.dispatchEvent(new Event("focus"));
    await wait(() => q("#last-change-redo"), "focus picked up Undo from second window");
    check(!q('.last-change [role="status"]')?.textContent.includes("Change put back"),
      "what was said about the earlier state must go: " + q('.last-change [role="status"]')?.textContent);
    // Put it back via second window and test visibilitychange too.
    await realFetch("/api/dots/eva/threads/th-morning/undo", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ change: "chg-chat-1", redo: true }),
    });
    document.dispatchEvent(new Event("visibilitychange"));
    await wait(() => q("#last-change-undo"), "visibilitychange picked up Redo from second window");

    // 6. Custom scenarios via fetch intercept:
    //    - 1 line (+1 line), not checked with reason, new_file, partly, later_commands, >8 files, long line
    //    - Nothing can come back
    //    - 409 open_in_terminal, 409 other_change, already: true
    //    - Stopped, Not finished (no assistant message -> below steps), empty answer, unknown answer, 404, busy
    //    - Other engine (codex) asks nothing, late response for another chat dropped
    const manyFiles = Array.from({ length: 20 }, (_, i) => ({
      path: i === 0 ? "notes.txt" : i === 1 ? "shop.py" : "file-" + i + ".py",
      added: i === 0 ? 1 : 0,
      removed: 0,
      new_file: i === 0,
      partly: i === 1,
    }));
    let mockMsgs = {
      "th-native": [
        { id: 101, dot_id: "eva", thread_id: "th-native", sender: "user", turn_id: "t-n1", route_engine: "harness", content: "Add note" },
        { id: 102, dot_id: "eva", thread_id: "th-native", sender: "assistant", turn_id: "t-n1", content: "Added note." },
      ],
      "th-codex": [
        { id: 201, dot_id: "eva", thread_id: "th-codex", sender: "user", turn_id: "t-c1", route_engine: "codex", content: "Ask codex" },
        { id: 202, dot_id: "eva", thread_id: "th-codex", sender: "assistant", turn_id: "t-c1", content: "Codex reply." },
      ],
      "th-failed": [
        {
          id: 301, dot_id: "eva", thread_id: "th-failed", sender: "user", turn_id: "t-f1",
          route_engine: "harness", turn_outcome: "failed", content: "Fix build",
          tools_used: [{ name: "edit", summary: "Edited app.py", failed: false }],
        },
      ],
      "th-stopped": [
        { id: 401, dot_id: "eva", thread_id: "th-stopped", sender: "user", turn_id: "t-s1", route_engine: "harness", content: "Stop me" },
        { id: 402, dot_id: "eva", thread_id: "th-stopped", sender: "assistant", turn_id: "t-s1", stopped: true, content: "Halfway." },
      ],
      "th-busy": [
        { id: 501, dot_id: "eva", thread_id: "th-busy", sender: "user", turn_id: "t-b1", route_engine: "harness", turn_outcome: "running", content: "Working" },
        { id: 502, dot_id: "eva", thread_id: "th-busy", sender: "assistant", turn_id: "t-b1", content: "Earlier." },
      ],
      "th-missing": [
        { id: 601, dot_id: "eva", thread_id: "th-missing", sender: "user", turn_id: "t-m1", route_engine: "harness", content: "Old turn" },
        { id: 602, dot_id: "eva", thread_id: "th-missing", sender: "assistant", turn_id: "t-m1", content: "Old reply." },
      ],
      "th-404": [
        { id: 701, dot_id: "eva", thread_id: "th-404", sender: "user", turn_id: "t-404", route_engine: "harness", content: "Missing endpoint" },
        { id: 702, dot_id: "eva", thread_id: "th-404", sender: "assistant", turn_id: "t-404", content: "No change API." },
      ],
    };
    const mockThreads = [
      { id: "th-native", dot_id: "eva", title: "Native custom", updated_at: "2026-12-03T16:40:00Z" },
      { id: "th-codex", dot_id: "eva", title: "Codex chat", updated_at: "2026-12-03T16:39:00Z" },
      { id: "th-failed", dot_id: "eva", title: "Failed chat", updated_at: "2026-12-03T16:38:00Z" },
      { id: "th-stopped", dot_id: "eva", title: "Stopped chat", updated_at: "2026-12-03T16:37:00Z" },
      { id: "th-busy", dot_id: "eva", title: "Busy chat", updated_at: "2026-12-03T16:36:00Z" },
      { id: "th-missing", dot_id: "eva", title: "Missing answer", updated_at: "2026-12-03T16:35:00Z" },
      { id: "th-404", dot_id: "eva", title: "Old server", updated_at: "2026-12-03T16:34:00Z" },
    ];
    let nativeChange = {
      id: "chg-n1",
      answer: "t-n1",
      undone: false,
      files: [{
        path: "notes.txt",
        added: 1,
        removed: 0,
        new_file: true,
        more: 12,
        rows: [{ sign: "+", line: 1, text: "x".repeat(220) }],
      }],
      more_files: 0,
      added: 1,
      removed: 0,
      tests: { passed: false, why: "Eva saw no test" },
    };
    let undoMode = "many";
    let freshGetCount = 0;
    let holdNativeChange = null;

    customRoutes = async (url, method, init) => {
      if (url.pathname === "/api/local/other-evas" && method === "GET") {
        if (url.searchParams.get("mine") === "mock-threads") {
          await new Promise((_, stop) => {
            init.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError")), { once: true });
          });
        }
        return Response.json({
          version: 99,
          computers: [],
          left_out: [],
          groups: { order: [], folded: [] },
          ask_again_seconds: 180,
          here: {
            mark: "mock-threads",
            rows: mockThreads.map((t) => ({
              kind: "chat", agent: t.dot_id, id: t.id, title: t.title, project: "",
              updated: t.updated_at, said: t.updated_at, state: "idle",
            })),
            more: 0,
            asks: [],
            archived: false,
            used: { routines: false, agents: false, build: false },
          },
        });
      }
      if (url.pathname === "/api/dots/eva/threads" && method === "GET") {
        return Response.json({ dot_id: "eva", threads: mockThreads, has_more: false });
      }
      if (url.pathname === "/api/dots/eva/messages" && method === "GET") {
        const tid = url.searchParams.get("thread_id") || "";
        return Response.json({ dot_id: "eva", thread_id: tid, messages: mockMsgs[tid] || [] });
      }
      if (url.pathname === "/api/dots/eva/threads/th-native/change" && method === "GET") {
        freshGetCount += 1;
        if (holdNativeChange) {
          await new Promise((r) => { holdNativeChange(r); });
          holdNativeChange = null;
        }
        const withLines = url.searchParams.get("lines") === "true";
        const ch = structuredClone(nativeChange);
        if (!withLines) ch.files.forEach((f) => delete f.rows);
        return Response.json({ change: ch });
      }
      if (url.pathname === "/api/dots/eva/threads/th-native/undo" && method === "POST") {
        const body = JSON.parse(init.body || "{}");
        if (undoMode === "many" && body.look) {
          return Response.json({
            files: manyFiles,
            commands: [],
            later_commands: ["rm -rf dist"],
            rounds: 3,
            change: nativeChange,
          });
        }
        if (undoMode === "nothing" && body.look) {
          return Response.json({
            files: [{ path: "notes.txt", added: 1, removed: 0, stays: "changed since then, so it stays as it is." }],
            commands: [],
            later_commands: [],
            change: nativeChange,
          });
        }
        if (undoMode === "409_term") {
          return Response.json({ code: "open_in_terminal", error: "Close this chat in the terminal first." }, { status: 409 });
        }
        if (undoMode === "409_other") {
          nativeChange = { ...nativeChange, id: "chg-n2", undone: true };
          return Response.json({ code: "other_change", error: "A newer change was made since then." }, { status: 409 });
        }
        if (undoMode === "already") {
          nativeChange = { ...nativeChange, undone: false };
          return Response.json({ already: true, error: "This change is already back.", files: [], commands: [], later_commands: [], change: nativeChange });
        }
      }
      if (url.pathname === "/api/dots/eva/threads/th-failed/change") {
        return Response.json({
          change: { id: "chg-f1", answer: "t-f1", undone: false, files: [{ path: "app.py", added: 1, removed: 0 }], more_files: 0, added: 1, removed: 0, tests: { passed: false, why: "Eva saw no test" } },
        });
      }
      if (url.pathname === "/api/dots/eva/threads/th-stopped/change") {
        return Response.json({
          change: { id: "chg-s1", answer: "t-s1", undone: false, files: [{ path: "app.py", added: 2, removed: 1 }], more_files: 0, added: 2, removed: 1, tests: { passed: false, why: "stopped early" } },
        });
      }
      if (url.pathname === "/api/dots/eva/threads/th-busy/change") {
        return Response.json({
          change: { id: "chg-b1", answer: "", undone: false, files: [{ path: "app.py", added: 1, removed: 1 }], more_files: 0, added: 1, removed: 1, tests: { passed: true } },
        });
      }
      if (url.pathname === "/api/dots/eva/threads/th-missing/change") {
        return Response.json({
          change: { id: "chg-m1", answer: "turn-does-not-exist", undone: false, files: [{ path: "app.py", added: 1, removed: 0 }], more_files: 0, added: 1, removed: 0, tests: { passed: true } },
        });
      }
      if (url.pathname === "/api/dots/eva/threads/th-404/change") {
        return Response.json({ error: "Not found" }, { status: 404 });
      }
      if (url.pathname === "/api/dots/eva/chat/live") {
        return new Response(new ReadableStream({
          start(c) { init.signal?.addEventListener("abort", () => { try { c.close(); } catch {} }, { once: true }); },
        }), { headers: { "Content-Type": "text/event-stream" } });
      }
      return null;
    };

    // Reload Chat to pick up custom threads.
    const { forgetMine } = await import("/ui/other-evas.js");
    forgetMine();
    location.hash = "#/settings";
    await wait(() => q("#settings-guide-open"), "settings");
    location.hash = "#/";
    await wait(() => q('.chat-msg.is-assistant[data-message-id="102"] .last-change'), "native custom loaded");

    // Check singular "1 line", "not checked: Eva saw no test" in quiet colour.
    const quietLine = q(".last-change-line").textContent.replace(/\s+/g, " ").trim();
    check(quietLine.includes("Done · 1 file, +1 line") && quietLine.includes("not checked: Eva saw no test"),
      "not checked line: " + quietLine);
    check(q(".last-change-quiet")?.textContent === "not checked: Eva saw no test", "quiet class missing");

    // Open See change: long 220-char line, new file tag, "… 12 more lines", no sideways page scroll.
    q("#last-change-see").click();
    await wait(() => q(".last-change-more"), "more lines shown");
    check(q(".last-change-tag.is-new")?.textContent === "new file", "new file tag");
    check(q(".last-change-more").textContent.includes("… 12 more lines"), "more lines text");
    noSideways("220-char diff line");

    // Press Undo with >8 files, new_file, partly, later_commands.
    q("#last-change-undo").click();
    await wait(() => q(".last-change-box"), "many-files box");
    const manyText = q(".last-change-box").textContent;
    check(manyText.includes("notes.txt goes away, it is new."), "new_file sentence");
    check(manyText.includes("Only the newest part of shop.py goes back, because somebody changed it in between."), "partly sentence");
    check(manyText.includes("and 12 more files"), "overflow sentence: " + manyText);
    check(all(".last-change-list li").length === 9, "8 files + 1 overflow item, got " + all(".last-change-list li").length);
    check(manyText.includes("Later commands ran, and what they did stays: rm -rf dist"), "later_commands sentence");
    check(manyText.includes("Eva worked on this job in 3 rounds, because its check failed. All of them go back together."), "rounds sentence");
    q("#last-change-keep").click();
    await wait(() => q("#last-change-undo"), "closed many box");

    // Nothing can come back: title + reasons + only Close button.
    undoMode = "nothing";
    q("#last-change-undo").click();
    await wait(() => q("#last-change-close"), "Nothing can come back box");
    check(q(".last-change-box").getAttribute("aria-label") === "Nothing can come back", "nothing title");
    check(!q("#last-change-confirm") && !q("#last-change-keep"), "only Close button");
    check(document.activeElement === q("#last-change-close"), "focus on Close");
    q("#last-change-close").click();
    await wait(() => q("#last-change-undo"), "closed nothing box");
    check(document.activeElement === q("#last-change-undo"), "focus back to Undo");

    // 409 open_in_terminal shows sentence in place.
    undoMode = "409_term";
    q("#last-change-undo").click();
    await wait(() => q('.last-change [role="status"]')?.textContent.includes("Close this chat in the terminal first."),
      "409 sentence shown in place");
    check(!q('.last-change [role="status"]').classList.contains("sr-only"), "409 sentence must be visible");

    // 409 other_change takes fresh state (GET) and shows server's sentence.
    undoMode = "409_other";
    const beforeGet = freshGetCount;
    q("#last-change-undo").click();
    await wait(() => q("#last-change-redo") && freshGetCount > beforeGet, "409 other_change fetched fresh state");
    check(q('.last-change [role="status"]').textContent.includes("A newer change was made since then."),
      "other_change sentence shown");

    // already: true takes fresh state (GET) and shows server's sentence.
    undoMode = "already";
    const beforeAlready = freshGetCount;
    q("#last-change-redo").click();
    await wait(() => q("#last-change-undo") && freshGetCount > beforeAlready, "already:true fetched fresh state");
    check(q('.last-change [role="status"]').textContent.includes("This change is already back."),
      "already sentence shown");

    // Non-Eva-Native (codex) chat asks NOTHING!
    changeCalls = [];
    await openThread("Codex chat");
    await wait(() => q('.chat-msg.is-assistant[data-message-id="202"]'), "codex chat opened");
    await new Promise((r) => setTimeout(r, 80));
    check(changeCalls.every((c) => !c.path.includes("th-codex")), "codex chat must not ask /change: " + JSON.stringify(changeCalls));
    check(!q(".last-change"), "codex chat must show no last-change");

    // Failed turn without assistant message: node below .chat-turn-steps, first word "Not finished".
    await openThread("Failed chat");
    await wait(() => q(".last-change .last-change-line"), "failed turn last-change");
    const steps = q(".chat-turn-steps");
    const failedLc = q(".last-change");
    check(steps && (steps.compareDocumentPosition(failedLc) & Node.DOCUMENT_POSITION_FOLLOWING),
      "without assistant message, last-change must be below .chat-turn-steps");
    check(q(".last-change-line", failedLc).textContent.includes("Not finished"),
      "failed turn first word: " + q(".last-change-line", failedLc).textContent);

    // Stopped turn: first word "Stopped".
    await openThread("Stopped chat");
    await wait(() => q('.chat-msg.is-assistant[data-message-id="402"] .last-change'), "stopped turn last-change");
    check(q(".last-change-line").textContent.includes("Stopped"),
      "stopped turn first word: " + q(".last-change-line").textContent);

    // Busy conversation + empty answer (under last assistant message): buttons disabled with title.
    await openThread("Busy chat");
    await wait(() => q('.chat-msg.is-assistant[data-message-id="502"] .last-change'), "empty answer under last assistant");
    for (const btn of all(".last-change .btn")) {
      check(btn.disabled && btn.getAttribute("title") === "Eva is at work here.",
        "busy button must be disabled with title: " + btn.textContent);
    }

    // Non-empty answer that matches no message: shown nowhere.
    await openThread("Missing answer");
    await wait(() => q('.chat-msg.is-assistant[data-message-id="602"]'), "missing answer chat opened");
    await new Promise((r) => setTimeout(r, 80));
    check(!q(".last-change"), "non-matching answer id must show nowhere");

    // 404 from /change shows nothing.
    await openThread("Old server");
    await wait(() => q('.chat-msg.is-assistant[data-message-id="702"]'), "404 chat opened");
    await new Promise((r) => setTimeout(r, 80));
    check(!q(".last-change"), "404 must show nothing");

    // Late response from another chat is dropped.
    let releaseLate = null;
    holdNativeChange = (done) => { releaseLate = done; };
    await openThread("Native custom");
    await wait(() => releaseLate, "native slow change in flight");
    await openThread("Stopped chat");
    await wait(() => q('.chat-msg.is-assistant[data-message-id="402"] .last-change'), "switched to stopped chat");
    releaseLate();
    await new Promise((r) => setTimeout(r, 80));
    check(q(".last-change-line").textContent.includes("Stopped"),
      "late response from another chat overwrote current chat: " + q(".last-change-line").textContent);

    // 7. Repairs 1–5 against real preview/changes.rs on th-morning.
    customRoutes = null;
    forgetMine();
    const setPreview = async (payload) => {
      const r = await realFetch("/api/preview/changes", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ key: "chat:eva:th-morning", ...payload }),
      });
      check(r.ok, "setPreview failed: " + r.status);
    };

    // 7a. Repair 1: working then free (hidden while working, polls every 1.5 s until free).
    await setPreview({
      working_polls: 1,
      change: {
        id: "chg-work-1",
        answer: "turn-morning-1",
        undone: false,
        total: 1,
        files: [{ path: "shop.py", added: 1, removed: 0 }],
        more_files: 0,
        added: 1,
        removed: 0,
        tests: { passed: true },
      },
    });
    location.hash = "#/settings";
    await wait(() => q("#settings-guide-open"), "settings before working check");
    const beforeWorkingGet = changeCalls.length;
    location.hash = "#/";
    await wait(() => q("#chat-input"), "chat back for working check");
    await openThread("Morning check-in");
    await wait(() => q('.chat-msg.is-assistant[data-message-id="2"]') && changeCalls.length > beforeWorkingGet,
      "morning article and first /change GET");
    // While working=true on the first GET, the card must stay completely hidden (no Done, no tick).
    await wait(() => !q(".last-change:not([hidden]) .last-change-line"), "working card must stay hidden");
    await new Promise((r) => setTimeout(r, 250));
    check(!q(".last-change:not([hidden]) .last-change-line"), "working card stayed hidden before poll");
    // After the 1.5 s poll, working becomes false and the card appears.
    await wait(() => q(".last-change:not([hidden]) .last-change-line"), "working polled until free");
    check(q(".last-change-line").textContent.includes("Done · 1 file"), "line after working finished");

    // 7b. Repair 1: busy=true disables buttons, polls until free.
    await setPreview({
      busy: true,
      change: {
        id: "chg-busy-1",
        answer: "turn-morning-1",
        undone: false,
        total: 1,
        files: [{ path: "shop.py", added: 1, removed: 0 }],
        more_files: 0,
        added: 1,
        removed: 0,
      },
    });
    window.dispatchEvent(new Event("focus"));
    await wait(() => q("#last-change-undo")?.disabled, "busy=true disables buttons");
    await setPreview({
      busy: false,
      change: {
        id: "chg-busy-1",
        answer: "turn-morning-1",
        undone: false,
        total: 1,
        files: [{ path: "shop.py", added: 1, removed: 0 }],
        more_files: 0,
        added: 1,
        removed: 0,
      },
    });
    await wait(() => q("#last-change-undo") && !q("#last-change-undo").disabled, "busy polled until free");

    // 7b2. The change of the next answer begins closed, also when the lines of the last one were open.
    const withRows = (id, answer) => ({
      busy: false,
      change: {
        id, answer, undone: false, total: 1, more_files: 0, added: 1, removed: 0,
        files: [{ path: "shop.py", added: 1, removed: 0, rows: [{ sign: "+", line: 1, text: "line of " + id }] }],
      },
    });
    await setPreview(withRows("chg-open-1", "turn-morning-1"));
    window.dispatchEvent(new Event("focus"));
    await new Promise((r) => setTimeout(r, 300));
    q("#last-change-see").click();
    await wait(() => q(".last-change-diff")?.textContent.includes("line of chg-open-1"), "lines of the first change open");
    await setPreview(withRows("chg-open-2", ""));
    window.dispatchEvent(new Event("focus"));
    await wait(() => !q(".last-change-diff") && q("#last-change-see")?.getAttribute("aria-expanded") === "false",
      "the change of the next answer must begin closed");

    // 7c. Repair 3: over 100 files, missed sentences, partly counts, and Redo with a file that stayed.
    const stayedFiles = Array.from({ length: 8 }, (_, i) => ({
      path: "kept-" + i + ".txt",
      added: 1,
      removed: 0,
      stays: "changed since then, so it stays as it is.",
    }));
    await setPreview({
      extra_left: 2,
      redo_stays: { "shop.py": "changed since then, so it stays as it is." },
      change: {
        id: "chg-big-1",
        answer: "turn-morning-1",
        undone: false,
        total: 105,
        back: 0,
        partly: 0,
        left: 0,
        missed: ["A generated folder was not kept."],
        files: [
          { path: "shop.py", added: 2, removed: 1 },
          ...stayedFiles.map(({ path, added, removed }) => ({ path, added, removed })),
        ],
        more_files: 96,
        added: 10,
        removed: 1,
      },
      undo_files: [
        { path: "shop.py", added: 2, removed: 1 },
        ...stayedFiles,
      ],
    });
    window.dispatchEvent(new Event("focus"));
    await wait(() => q(".last-change-line")?.textContent.includes("Done · 105 files"), "Done uses change.total=105");
    check(q(".last-change-missed")?.textContent.includes("A generated folder was not kept."), "missed shown below Done");

    q("#last-change-undo").click();
    await wait(() => q(".last-change-box"), "big undo box");
    check(q(".last-change-box").textContent.includes("A generated folder was not kept."), "missed shown in box");
    q("#last-change-confirm").click();
    await wait(() => q("#last-change-redo"), "big undo finished");
    const bigUndone = q(".last-change-line").textContent.replace(/\s+/g, " ").trim();
    check(bigUndone.includes("Undone · 95 files are as before, 10 stay as they are"), "true numbers: " + bigUndone);
    const stayedItems = all(".last-change-stayed li");
    check(stayedItems.length === 9 && stayedItems[8].textContent.includes("and 2 more files"),
      "8 named + and 2 more files, got: " + stayedItems.map((el) => el.textContent).join(" | "));
    check(q(".last-change-missed")?.textContent.includes("A generated folder was not kept."), "missed shown after Undo");

    // Redo leaves shop.py with stays; stays visible immediately AND after reload.
    q("#last-change-redo").click();
    await wait(() => q("#last-change-undo"), "redo completed");
    await wait(() => q(".last-change-stayed")?.textContent.includes("shop.py changed since then, so it stays as it is."),
      "redo stayed file named below Done");
    location.hash = "#/settings";
    await wait(() => q("#settings-guide-open"), "settings before reload");
    location.hash = "#/";
    await wait(() => q("#chat-input"), "chat after reload");
    await openThread("Morning check-in");
    await wait(() => q(".last-change-stayed")?.textContent.includes("shop.py changed since then, so it stays as it is."),
      "redo stayed file survives reload in Chat");

    // Partly counts: "Undone · 1 file is back only in part" and "Undone · 1 file is as before, 1 back only in part".
    await setPreview({
      change: {
        id: "chg-partly-1",
        answer: "turn-morning-1",
        undone: true,
        total: 1,
        back: 0,
        partly: 1,
        left: 0,
        files: [{ path: "shop.py", added: 1, removed: 0, partly: true }],
        more_files: 0,
        added: 1,
        removed: 0,
      },
    });
    window.dispatchEvent(new Event("focus"));
    await wait(() => q(".last-change-line")?.textContent.includes("Undone · 1 file is back only in part"),
      "only partly line");
    check(q(".last-change-stayed")?.textContent.includes("Only the newest part of shop.py went back"), "partly named below");

    await setPreview({
      change: {
        id: "chg-partly-2",
        answer: "turn-morning-1",
        undone: true,
        total: 2,
        back: 1,
        partly: 1,
        left: 0,
        files: [
          { path: "a.py", added: 1, removed: 0 },
          { path: "shop.py", added: 1, removed: 0, partly: true },
        ],
        more_files: 0,
        added: 2,
        removed: 0,
      },
    });
    window.dispatchEvent(new Event("focus"));
    await wait(() => q(".last-change-line")?.textContent.includes("Undone · 1 file is as before, 1 back only in part"),
      "back + partly line");

    // 7d. Repairs 4 & 5: single unsure file only (disabled Undo it + hint, tag in See change, max-height & scroll).
    const tallRows = Array.from({ length: 60 }, (_, i) => ({ sign: "+", line: i + 1, text: "line " + (i + 1) }));
    await setPreview({
      change: {
        id: "chg-unsure-1",
        answer: "turn-morning-1",
        undone: false,
        total: 1,
        files: [{ path: "mine.txt", added: 1, removed: 0, unsure: true, rows: tallRows }],
        more_files: 0,
        added: 60,
        removed: 0,
      },
      undo_files: [{
        path: "mine.txt",
        added: 1,
        removed: 0,
        unsure: true,
        stays: "changed while a command ran, so it stays as it is",
      }],
    });
    window.dispatchEvent(new Event("focus"));
    await wait(() => q("#last-change-see") && !q("#last-change-see").disabled, "unsure change loaded");

    // Repair 5: See change opens with max-height <= min(50vh, 26rem), scrolls inside, tag shown, Done+buttons visible above composer & Latest not over them.
    q("#last-change-see").click();
    await wait(() => q(".last-change-diff .last-change-row"), "tall diff loaded");
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const tallDiff = q(".last-change-diff");
    const maxAllowed = Math.min(window.innerHeight * 0.5, 26 * 16) + 2;
    check(tallDiff.getBoundingClientRect().height <= maxAllowed,
      "diff taller than min(50vh, 26rem): " + tallDiff.getBoundingClientRect().height + " > " + maxAllowed);
    check(tallDiff.scrollHeight > tallDiff.clientHeight, "tall diff must scroll inside");
    check(q(".last-change-tag.is-unsure")?.textContent === "while a command ran", "unsure tag missing");
    const composerRect = q(".chat-composer-wrap")?.getBoundingClientRect();
    const actsRect = q(".last-change .last-change-acts")?.getBoundingClientRect();
    const doneRect = q(".last-change .last-change-line")?.getBoundingClientRect();
    if (composerRect && composerRect.height > 0 && actsRect && doneRect) {
      check(doneRect.bottom <= composerRect.top + 2 && actsRect.bottom <= composerRect.top + 2,
        "Done line & buttons hidden behind composer: acts=" + actsRect.bottom + " composer=" + composerRect.top);
    }
    const latestBtn = q("#chat-jump-latest");
    if (latestBtn && !latestBtn.hidden && actsRect && doneRect) {
      const lr = latestBtn.getBoundingClientRect();
      const overlaps = !(lr.right < actsRect.left || lr.left > actsRect.right || lr.bottom < doneRect.top || lr.top > actsRect.bottom);
      check(!overlaps, "Latest button overlaps Done line or buttons");
    }

    // Repair 4: single unsure file box -> singular heading, disabled Undo it + hint, 44px phone height, checking enables & sends also.
    q("#last-change-undo").click();
    await wait(() => q(".last-change-unsure"), "single unsure box");
    check(q(".last-change-unsure-head").textContent === "Changed while a command ran. Eva cannot tell whether you wrote it:",
      "singular unsure heading: " + q(".last-change-unsure-head").textContent);
    check(!q(".last-change-box input") && !q("#last-change-choose") && !q("#last-change-confirm") && !q("#last-change-sure"),
      "one file of a command needs no tick: " + q(".last-change-box").textContent);
    check(q(".last-change-unsure-row").textContent.includes("mine.txt loses its 1 new line"), "unsure label");
    check(q("#last-change-all").textContent === "Undo all, I did not write it" && !q("#last-change-all").disabled, "one press for all");
    check(document.activeElement?.id === "last-change-keep", "Enter twice must not take back what a person may have written");
    undoCalls = [];
    q("#last-change-all").click();
    await wait(() => q("#last-change-redo"), "unsure undo succeeded");
    check(JSON.stringify(undoCalls[0].body.also) === JSON.stringify(["mine.txt"]),
      "also payload: " + JSON.stringify(undoCalls[0].body));

    // Multiple unsure files: plural heading + All of them + focus stays.
    await setPreview({
      change: {
        id: "chg-unsure-2",
        answer: "turn-morning-1",
        undone: false,
        total: 2,
        files: [
          { path: "mine.txt", added: 1, removed: 0, unsure: true },
          { path: "two.txt", added: 0, removed: 2, unsure: true },
        ],
        more_files: 0,
        added: 1,
        removed: 2,
      },
      undo_files: [
        { path: "mine.txt", added: 1, removed: 0, unsure: true, stays: "changed while a command ran, so it stays as it is" },
        { path: "two.txt", added: 0, removed: 2, unsure: true, stays: "changed while a command ran, so it stays as it is" },
      ],
    });
    window.dispatchEvent(new Event("focus"));
    await wait(() => q("#last-change-undo"), "multi unsure loaded");
    q("#last-change-undo").click();
    await wait(() => q("#last-change-choose"), "multi unsure box");
    check(q("#last-change-all").textContent === "Undo all, I wrote none of them" && !q("#last-change-sure"), "buttons of the multi unsure box");
    q("#last-change-choose").click();
    await wait(() => q('[data-lc-unsure-all]'), "ticks with All of them");
    check(q("#last-change-confirm").disabled && !q("#last-change-all"), "Undo it disabled when nothing chosen");
    check(q(".last-change-hint")?.textContent === "Choose what goes back.", "missing choose hint");
    if (window.innerWidth < 768) {
      const rh = q(".last-change-check-row").getBoundingClientRect().height;
      check(rh >= 43.5, "phone checkbox row height < 44px: " + rh);
    }
    check(q(".last-change-unsure-head").textContent === "Changed while a command ran. Eva cannot tell whether you wrote them:",
      "plural unsure heading");
    const allCb = q('[data-lc-unsure-all]');
    allCb.focus();
    allCb.click();
    await wait(() => !q("#last-change-confirm").disabled && all('[data-lc-unsure]').every((el) => el.checked),
      "All of them checks every unsure box");
    check(document.activeElement?.hasAttribute("data-lc-unsure-all"), "focus stays on All of them after redraw");
    q("#last-change-keep").click();
    await wait(() => q("#last-change-undo"), "closed multi unsure box");

    // 7e. Repair 2: already sentence dropped when follow-up GET /change disagrees with undone, and immediate + 1.5s recheck happen.
    let recheckGets = 0;
    let simulatedUndone = true;
    customRoutes = async (url, method) => {
      if (url.pathname.endsWith("/th-morning/undo") && method === "POST") {
        return Response.json({
          already: true,
          error: "This change was already undone.",
          files: [],
          commands: [],
          later_commands: [],
          change: { id: "chg-unsure-2", answer: "turn-morning-1", undone: true, total: 2, back: 2, partly: 0, left: 0, files: [] },
        });
      }
      if (url.pathname.endsWith("/th-morning/change") && method === "GET") {
        recheckGets += 1;
        // First immediate GET sees undone=true; second 1.5s GET sees undone=false (flipped on disk by another window).
        if (recheckGets >= 2) simulatedUndone = false;
        return Response.json({
          busy: false,
          change: {
            id: "chg-unsure-2",
            answer: "turn-morning-1",
            undone: simulatedUndone,
            total: 2,
            back: simulatedUndone ? 2 : 0,
            partly: 0,
            left: 0,
            files: [{ path: "mine.txt", added: 1, removed: 0 }],
            more_files: 0,
            added: 1,
            removed: 0,
          },
        });
      }
      return null;
    };
    q("#last-change-undo").click();
    await wait(() => recheckGets >= 1 && q('.last-change [role="status"]')?.textContent.includes("already undone"),
      "already sentence shown while undone=true");
    // 1.5 s recheck flips undone to false -> UI becomes Undo and stale "already undone" sentence is dropped.
    await wait(() => recheckGets >= 2 && q("#last-change-undo"), "1.5 s recheck updated state from disk");
    check(!q('.last-change [role="status"]')?.textContent.includes("already undone"),
      "stale already sentence must be dropped when undone no longer fits: " + q('.last-change [role="status"]')?.textContent);

    return "ok";
  } catch (err) {
    return (err && err.stack ? err.stack : String(err)) + "\n" + location.href;
  } finally {
    window.fetch = realFetch;
  }
})();
