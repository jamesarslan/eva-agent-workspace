(async () => {
  const q = (s) => document.querySelector(s);
  const all = (s) => [...document.querySelectorAll(s)];
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + "\n" + (q(".chat-view")?.innerText || "").slice(0, 600));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const button = (label, root = document) => [...root.querySelectorAll("button")].find((b) => b.textContent.trim() === label);
  const row = (title) => q(`#one-list .chat-thread-row[data-chat-title="${title}"]`);
  const options = () => all('#cmd-palette-list [role="option"]');
  const chosen = () => q('#cmd-palette-list [role="option"][aria-selected="true"]');
  const press = (key) => q("#cmd-palette-input").dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  const find = async (words) => {
    if (!q("#cmd-palette").open) q("#cmd-palette-btn").click();
    await wait(() => q("#cmd-palette").open, "search open");
    const field = q("#cmd-palette-input");
    field.focus();
    field.value = words;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const closeFind = async () => {
    press("Escape");
    await wait(() => !q("#cmd-palette").open, "search closed");
  };
  const menu = async (title) => {
    row(title).querySelector(".chat-menu-btn").click();
    [...document.querySelectorAll(".menu-item")].find((b) => b.textContent.trim() === "Rename…").click();
    await wait(() => q("#chat-delete"), "options of " + title);
  };

  await wait(() => row("Morning check-in"), "chats");

  // Words from a message find the chat, and opening it shows that message.
  await find("webhook BACKOFF");
  await wait(() => options().find((o) => o.textContent.includes("Morning check-in")), "search result");
  const found = options().find((o) => o.textContent.includes("Morning check-in"));
  check(found.querySelector("mark")?.textContent === "backoff" &&
    found.querySelector(".palette-item-line")?.textContent.includes("Two runs finished cleanly"), "matching line: " + found.textContent);
  check(document.activeElement === q("#cmd-palette-input"), "typing goes on in the search box");
  found.click();
  await wait(() => !q("#cmd-palette").open && q('[data-message-id="2"].is-found'), "found message");

  // Arrows and Enter work, and a late answer from eva-d never moves the chosen row.
  row("General").querySelector(".chat-thread-item").click();
  await wait(() => row("General")?.querySelector(".chat-thread-item.is-active") && !q('[data-message-id="2"]'), "General");
  const real = window.fetch;
  let releaseSearch, holdSearch = new Promise((done) => { releaseSearch = done; });
  window.fetch = async (input, init) => {
    if (holdSearch && new URL(String(input.url || input), location.href).pathname === "/api/search") await holdSearch;
    return real(input, init);
  };
  await find("runs");
  await wait(() => options().length >= 2 && chosen()?.id === "cmd-opt-view-runs", "immediate pages");
  press("ArrowDown");
  check(chosen()?.id === "cmd-opt-view-watch-factory" && q("#cmd-palette-input").getAttribute("aria-activedescendant") === "cmd-opt-view-watch-factory", "ArrowDown");
  press("ArrowUp");
  check(chosen()?.id === "cmd-opt-view-runs", "ArrowUp");
  press("ArrowDown");
  check(chosen()?.id === "cmd-opt-view-watch-factory", "ArrowDown again");
  holdSearch = null;
  releaseSearch();
  await wait(() => q("#cmd-opt-chat-chat-eva-th-morning"), "late search result");
  check(options()[0].id === "cmd-opt-chat-chat-eva-th-morning", "late chat arrived before pages");
  check(chosen()?.id === "cmd-opt-view-watch-factory", "a late answer moved the chosen row: " + chosen()?.id);
  for (let i = options().indexOf(chosen()); i > 0; i--) press("ArrowUp");
  check(chosen()?.id === "cmd-opt-chat-chat-eva-th-morning", "ArrowUp reaches the found chat");
  press("Enter");
  await wait(() => !q("#cmd-palette").open && q('[data-message-id="2"].is-found'), "Enter opens found message");
  window.fetch = real;

  await find("nothing has these words");
  await wait(() => q("#cmd-opt-ask-eva"), "no result");
  check(options().length === 1 && q("#cmd-palette-list").textContent.includes("Nothing with “nothing has these words”"), "only Ask Eva");
  await closeFind();

  // Delete the open chat, look at what is left, and take it back.
  await menu("Morning check-in");
  q("#chat-delete").click();
  await wait(() => !row("Morning check-in") && q("#chat-undo"), "deleted");
  check(!q(".chat-thread .chat-msg") && !q("dialog[open]"), "the deleted chat is closed");
  await find("webhook backoff");
  await wait(() => q("#cmd-opt-ask-eva"), "deleted search done");
  check(!options().some((o) => o.textContent.includes("Morning check-in")), "a deleted chat is not found");
  await closeFind();
  q("#chat-undo").click();
  await wait(() => row("Morning check-in") && q('[data-message-id="2"]') && !q("#chat-undo"), "undone");

  // Archive it. It leaves the list, is still found in Search, opens from the archive and comes back.
  await menu("Morning check-in");
  check(q("#chat-move"), "the open chat can move");
  q("#chat-archive").click();
  await wait(() => !row("Morning check-in") && q("#chat-undo"), "archived");
  await find("webhook backoff");
  await wait(() => options().find((o) => o.textContent.includes("Morning check-in")), "archived chat found");
  const archived = options().find((o) => o.textContent.includes("Morning check-in"));
  check(archived.querySelector(".palette-item-hint")?.textContent.includes("Archived") &&
    archived.querySelector(".palette-item-line")?.textContent.includes("Two runs finished cleanly"), "archived search row: " + archived.textContent);
  await closeFind();
  await wait(() => q("#one-list .chat-archive summary"), "archive section");
  q("#one-list .chat-archive summary").click();
  await wait(() => q("#one-list .chat-archive .chat-thread-item"), "archive");
  q("#one-list .chat-archive .chat-thread-item").click();
  await wait(() => q('[data-message-id="2"]'), "open archived chat");
  button("Bring back", q("#one-list .chat-archive")).click();
  await wait(() => !button("Bring back") && row("Morning check-in"), "brought back");

  // Another chat can be renamed from the list without opening it.
  await menu("General");
  check(!q("#chat-move"), "only the open chat can move");
  const name = q("#chat-rename");
  name.value = "Garden plans";
  name.dispatchEvent(new Event("input", { bubbles: true }));
  button("Save name").click();
  await wait(() => row("Garden plans"), "renamed");
  check(q('[data-message-id="2"]'), "the open chat stayed");

  // Fault 2: an older non-archived chat past the first 500 opens from Search and links, survives refresh, and can be written to.
  const oldChat = { id: "th-old-900", title: "Ancient notes", agent: "eva", project_id: "", updated_at: "2026-11-01T10:00:00Z", archived_at: null };
  let threadsReads = 0, bumpOther = false;
  const sentThreads = [];
  const sse = (events) => new Response(new ReadableStream({
    start(ctrl) {
      const enc = new TextEncoder();
      for (const [name, data] of events) ctrl.enqueue(enc.encode("event: " + name + "\ndata: " + JSON.stringify(data) + "\n\n"));
      ctrl.close();
    },
  }), { headers: { "content-type": "text/event-stream" } });
  const heard = [];
  const ear = new MutationObserver(() => {
    const text = q("#live-announcer")?.textContent?.trim();
    if (text) heard.push(text);
  });
  ear.observe(q("#live-announcer"), { childList: true, characterData: true, subtree: true });

  let customList = null, holdScout = null;
  window.fetch = async (input, init = {}) => {
    const url = new URL(String(input.url || input), location.href);
    const method = init.method || "GET";
    if (holdScout && url.pathname === "/api/dots/scout/threads" && method === "GET") await holdScout;
    if (customList && url.pathname === "/api/local/other-evas" && method === "GET") {
      if (url.searchParams.get("mine") === customList.mark) {
        return new Promise((_, stop) => init.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError"))));
      }
      return Response.json({ version: 1, computers: [], left_out: [], groups: { order: [], folded: [] }, ask_again_seconds: 180, here: customList });
    }
    if (url.pathname === "/api/search" && method === "POST") {
      const term = (JSON.parse(init.body).q || "").toLowerCase();
      if (term === "fossil") {
        return Response.json({ found: [{ kind: "chat", agent: "eva", id: "th-old-900", title: "Ancient notes", project: "",
          archived: false, at: "2026-11-01T10:00:00Z", by: "eva", line: "Found a fossil in the garden.", message_id: 901 }], more: false });
      }
      if (term === "backend") {
        return Response.json({ found: [
          { kind: "chat", agent: "eva", id: "th-srv-99", title: "Old backend notes", project: "", archived: false,
            at: "2026-10-01T10:00:00Z", by: "eva", line: "backend retry policy", message_id: 99 },
          { kind: "session", agent: "claude", id: "ws_dup1", title: "Backend deploy", project: "backend", archived: false,
            at: "2026-12-03T10:00:00Z", by: "you", line: "deploy backend now" },
        ], more: false });
      }
      if (term === "overflow") {
        return Response.json({ found: Array.from({ length: 45 }, (_, i) => ({
          kind: "chat", agent: "eva", id: "th-ov-" + i, title: "Overflow " + i, project: "", archived: false,
          at: "2026-11-01T10:00:00Z", by: "eva", line: "overflow hit " + i, message_id: 1000 + i,
        })), more: false });
      }
    }
    if (url.pathname === "/api/references" && method === "GET" && url.searchParams.get("q") === "th-old-900") {
      return Response.json({ chats: [oldChat], sessions: [] });
    }
    if (url.pathname === "/api/dots/eva/threads" && method === "GET") {
      const res = await real(input, init);
      const body = await res.json();
      body.has_more = true;
      if (url.searchParams.get("limit") === "3" && bumpOther && body.threads[0]) {
        body.threads[0] = { ...body.threads[0], updated_at: "2099-01-01T00:00:00Z" };
        bumpOther = false;
      } else {
        threadsReads++;
      }
      return Response.json(body);
    }
    if (url.pathname === "/api/dots/eva/messages" && method === "GET" && url.searchParams.get("thread_id") === "th-old-900") {
      return Response.json({ dot_id: "eva", thread_id: "th-old-900", messages: [
        { id: 900, sender: "user", content: "Digging" },
        { id: 901, sender: "assistant", content: "Found a fossil in the garden." },
      ] });
    }
    if (method === "POST" && /\/api\/dots\/eva\/chat\/(routed\/)?stream$/.test(url.pathname)) {
      const body = JSON.parse(init.body);
      sentThreads.push(body.thread_id || "");
      if (body.thread_id === "th-old-900") {
        return sse([
          ["started", { turn_id: "turn-900", message_id: 902 }],
          ["reply", { reply: { id: 903, sender: "assistant", content: "Noted in ancient chat.", turn_id: "turn-900" } }],
        ]);
      }
    }
    return real(input, init);
  };

  try {
    await find("fossil");
    await wait(() => q("#cmd-opt-chat-chat-eva-th-old-900"), "old chat in search");
    q("#cmd-opt-chat-chat-eva-th-old-900").click();
    await wait(() => !q("#cmd-palette").open && q('[data-message-id="901"].is-found'), "old chat opened and scrolled");
    // Refresh the list while the old chat is open: it stays open.
    const readsBefore = threadsReads;
    bumpOther = true;
    window.dispatchEvent(new Event("focus"));
    await wait(() => threadsReads > readsBefore, "list refreshed");
    check(q('[data-message-id="901"]') && q(".chat-proj-bar")?.textContent.includes("Ancient notes"), "old chat survived refresh");
    // Write into the old chat.
    const box = q("#chat-input");
    box.value = "Still digging";
    box.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => !q("#chat-send-btn")?.disabled, "send ready in old chat");
    q("#chat-send-btn").click();
    await wait(() => sentThreads.length > 0 && q(".chat-thread")?.textContent.includes("Noted in ancient chat."), "sent to old chat");
    check(sentThreads.at(-1) === "th-old-900", "wrong thread written: " + sentThreads.at(-1));
    // Opening an old chat by link also keeps it open.
    row("Garden plans").querySelector(".chat-thread-item").click();
    await wait(() => !q('[data-message-id="901"]'), "left old chat");
    location.hash = "#/chat/eva/th-old-900";
    await wait(() => location.hash === "#/chat/eva/th-old-900" && q('[data-message-id="901"]'), "old chat opened by link");

    // Fault 4: server hits come before 40+ project-only rows, Work sessions are not duplicated and get valid IDs, and count is true.
    const nowIso = new Date().toISOString();
    customList = {
      mark: "fault4-list",
      rows: [
        { kind: "session", agent: "Claude Code", id: "ws_dup1", title: "Backend deploy", project: "backend", updated: nowIso, said: nowIso, state: "idle" },
        ...Array.from({ length: 45 }, (_, i) => ({
          kind: "chat", agent: "eva", id: "th-proj-" + i, title: "Task " + (i + 1), project: "backend",
          updated: nowIso, said: nowIso, state: "idle",
        })),
      ],
      more: 0, asks: [], archived: false, used: { routines: false, agents: true, build: false },
    };
    const { refreshMine } = await import("/ui/other-evas.js");
    refreshMine();
    await wait(() => q('#one-list [data-key="chat eva th-proj-0"]'), "project rows loaded");
    heard.length = 0;
    await find("backend");
    await wait(() => q("#cmd-opt-chat-chat-eva-th-srv-99") && heard.some((h) => h.includes("these words")), "backend server hits");
    const backendOpts = options();
    check(backendOpts[0].id === "cmd-opt-chat-chat-eva-th-srv-99", "server chat hit not first: " + backendOpts[0].id);
    check(backendOpts[1].id === "cmd-opt-chat-session-ws_dup1", "Work session hit id wrong: " + backendOpts[1].id);
    check(backendOpts.filter((o) => o.textContent.includes("Backend deploy")).length === 1, "Work session duplicated");
    check(backendOpts.every((o) => !/\s/.test(o.id)), "illegal space in option id");
    const activeId = q("#cmd-palette-input").getAttribute("aria-activedescendant");
    check(activeId === "cmd-opt-chat-session-ws_dup1" && document.getElementById(activeId) === backendOpts[1], "broken aria-activedescendant: " + activeId);
    press("ArrowUp");
    check(q("#cmd-palette-input").getAttribute("aria-activedescendant") === "cmd-opt-chat-chat-eva-th-srv-99", "ArrowUp did not reach server hit");
    check(heard.at(-1) === "2 chats have these words.", "wrong announced count: " + heard.at(-1));

    // When the server sends >40 hits, the announced count matches the 40 shown.
    heard.length = 0;
    await find("overflow");
    await wait(() => q("#cmd-opt-chat-chat-eva-th-ov-0") && heard.some((h) => h.includes("these words")), "overflow hits");
    check(options().filter((o) => o.id.startsWith("cmd-opt-chat-")).length === 40, "expected 40 shown");
    check(heard.at(-1) === "40 chats have these words.", "announced more than shown: " + heard.at(-1));
    check(q("#cmd-palette-list .palette-note")?.textContent.includes("There are more."), "missing more note");
    await closeFind();

    // Restore normal list before Fault 6 checks.
    customList = null;
    refreshMine();
    await wait(() => row("Repository health"), "normal list back");

    // Fault 6: Ask Eva switches to Eva and never touches a waiting draft; resuming another agent's draft has no await race.
    q("#nav-new").click();
    await wait(() => !q(".chat-thread .chat-msg") && q("#chat-input")?.getAttribute("aria-label") === "Message Eva", "new chat with Eva");
    q("#chat-input").value = "Private waiting draft";
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    row("Repository health").querySelector(".chat-thread-item").click();
    await wait(() => q("#chat-input")?.getAttribute("aria-label") === "Message Scout", "Scout opened");
    await find("public search question");
    await wait(() => q("#cmd-opt-ask-eva"), "Ask Eva option");
    q("#cmd-opt-ask-eva").click();
    await wait(() => !q("#cmd-palette").open && q("#chat-input")?.getAttribute("aria-label") === "Message Eva", "switched to Eva");
    check(q("#chat-input").value === "Private waiting draft", "waiting draft was touched: " + q("#chat-input").value);
    check(q(".chat-send-issue")?.textContent.includes("public search question"), "search question not shown alongside draft");

    // When Eva's new-chat draft is empty, Ask Eva fills it for Eva even when invoked from another agent.
    q("#chat-input").value = "";
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    row("Repository health").querySelector(".chat-thread-item").click();
    await wait(() => q("#chat-input")?.getAttribute("aria-label") === "Message Scout", "Scout opened again");
    await find("fresh question for eva");
    await wait(() => q("#cmd-opt-ask-eva"), "Ask Eva option again");
    q("#cmd-opt-ask-eva").click();
    await wait(() => !q("#cmd-palette").open && q("#chat-input")?.getAttribute("aria-label") === "Message Eva" && q("#chat-input").value === "fresh question for eva", "Ask Eva filled empty draft for Eva");

    // Resuming another agent's parked new-chat draft does not snap back after navigating away.
    row("Repository health").querySelector(".chat-thread-item").click();
    await wait(() => q("#chat-input")?.getAttribute("aria-label") === "Message Scout", "Scout for draft");
    q("#nav-new").click();
    await wait(() => !q(".chat-thread .chat-msg") && q("#chat-input")?.getAttribute("aria-label") === "Message Scout", "Scout new chat");
    q("#chat-input").value = "Scout parked draft";
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    row("Morning check-in").querySelector(".chat-thread-item").click();
    await wait(() => q("#chat-input")?.getAttribute("aria-label") === "Message Eva" && q('#one-list [data-key="draft scout "]'), "Eva back and Scout draft listed");
    let releaseScout;
    holdScout = new Promise((done) => { releaseScout = done; });
    q('#one-list [data-key="draft scout "]').click();
    check(q("#chat-input")?.getAttribute("aria-label") === "Message Scout" && q("#chat-input").value === "Scout parked draft", "Scout draft did not open immediately");
    location.hash = "#/settings";
    await wait(() => q("#settings-pages-panel"), "navigated to Settings");
    holdScout = null;
    releaseScout();
    await new Promise((done) => setTimeout(done, 150));
    check(location.hash === "#/settings" && q("#settings-pages-panel"), "snapped back from Settings after late fetch: " + location.hash);
  } finally {
    ear.disconnect();
    window.fetch = real;
  }
  return "ok";
})()
