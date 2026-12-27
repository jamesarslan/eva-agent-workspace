// Starting on a non-Chat page (#/settings) still loads agent and project names for #one-list and
// Search, opens Archived and Move to a project…, hides Open beside outside Chat, shows Open for
// the last-open chat, and lets row menus act on chats #201-#500.
(async () => {
  const q = (s, root = document) => root.querySelector(s);
  const all = (s, root = document) => [...root.querySelectorAll(s)];
  const check = (ok, message) => { if (!ok) throw Error(innerWidth + "px: " + message); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error(innerWidth + "px timeout: " + label);
      await new Promise((done) => setTimeout(done, 15));
    }
    return fn();
  };
  const openRail = async () => {
    if (document.body.dataset.rail !== "away") return;
    q("#chat-threads-btn").click();
    await wait(() => document.body.dataset.rail === "over", "drawer open");
  };
  const closeMenu = async () => {
    const m = q('.menu[role="menu"]');
    if (!m) return;
    m.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await wait(() => !q('.menu[role="menu"]'), "menu closed");
  };

  // Fault 5: without ever visiting Chat, Projects fold, agent names and project Search work on #/settings.
  check(location.hash === "#/settings", "expected to start on Settings");
  await openRail();
  await wait(() => q('#one-list [data-key="fold listProjects"]'), "Projects fold on Settings");
  await wait(() => q('#one-list [data-key="chat scout th-scout-1"] small')?.textContent === "Scout", "agent name on Settings");

  q("#cmd-palette-btn").click();
  await wait(() => q("#cmd-palette")?.open, "Search open on Settings");
  const field = q("#cmd-palette-input");
  field.value = "notes-app";
  field.dispatchEvent(new Event("input", { bubbles: true }));
  await wait(() => q("#cmd-opt-proj-p_notes"), "project in Search on Settings");
  field.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  await wait(() => !q("#cmd-palette").open, "Search closed");

  const real = window.fetch;
  const nowIso = new Date().toISOString();
  const scoutThreads = Array.from({ length: 260 }, (_, i) => ({
    id: "th-scout-" + (i + 1), dot_id: "scout", title: "Scout chat " + (i + 1),
    project_id: null, created_at: nowIso, updated_at: nowIso,
  }));
  let seenLimit = 0;
  window.fetch = async (input, init = {}) => {
    const url = new URL(String(input.url || input), location.href);
    const method = init.method || "GET";
    if (url.pathname === "/api/local/other-evas" && method === "GET") {
      if (url.searchParams.get("mine") === "non-chat-1") {
        return new Promise((_, stop) => init.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError"))));
      }
      return Response.json({
        version: 1, computers: [], left_out: [], groups: { order: [], folded: [] }, ask_again_seconds: 180,
        here: {
          mark: "non-chat-1",
          rows: [
            { kind: "chat", agent: "eva", id: "th-main", title: "General", project: "", updated: nowIso, said: nowIso, state: "idle" },
            { kind: "chat", agent: "eva", id: "th-morning", title: "Morning check-in", project: "demo-repo", project_id: "p_demo", updated: nowIso, said: nowIso, state: "idle" },
            { kind: "chat", agent: "scout", id: "th-scout-250", title: "Scout chat 250", project: "", updated: nowIso, said: nowIso, state: "idle" },
          ],
          more: 0, asks: [], archived: true, used: { routines: false, agents: true, build: false },
        },
      });
    }
    if (url.pathname === "/api/dots/eva/threads" && method === "GET" && url.searchParams.get("archived") === "true") {
      return Response.json({ threads: [{ id: "th-arch-1", dot_id: "eva", title: "Old archived chat",
        updated_at: "2026-12-01T10:00:00Z", archived_at: "2026-12-02T10:00:00Z" }] });
    }
    // Enforce the daemon's real 200-row default when ?limit= is omitted.
    if (url.pathname === "/api/dots/scout/threads" && method === "GET") {
      if (url.searchParams.get("archived") === "true") return Response.json({ threads: [] });
      const limit = Number(url.searchParams.get("limit")) || 200;
      seenLimit = limit;
      return Response.json({ dot_id: "scout", threads: scoutThreads.slice(0, limit), has_more: scoutThreads.length > limit });
    }
    return real(input, init);
  };

  try {
    const { refreshMine } = await import("/ui/other-evas.js");
    refreshMine();
    await openRail();
    await wait(() => q('#one-list [data-chat-id="th-scout-250"]') && q("#one-list .chat-archive summary"), "updated list and archive");

    // Fault 5: Archived loads archived chats before Chat has ever been opened.
    q("#one-list .chat-archive summary").click();
    await wait(() => q("#one-list .chat-archive")?.textContent.includes("Old archived chat"), "archived chat listed on Settings");

    // Fault 5: Move to a project… works right from a non-Chat start page (before Chat was ever opened).
    q('#one-list [data-chat-id="th-morning"] .chat-menu-btn').click();
    await wait(() => q('.menu[role="menu"]'), "menu for Morning check-in on Settings");
    let labels = all('.menu[role="menu"] .menu-item').map((b) => b.textContent.trim());
    check(!labels.includes("Open beside"), "Open beside offered on Settings: " + labels);
    all('.menu[role="menu"] .menu-item').find((b) => b.textContent.trim() === "Move to a project…").click();
    await wait(() => q("#project-dialog[open] #chat-move") && location.hash === "#/chat/eva/th-morning", "Move to a project dialog with selector");
    q("#project-dialog").close();
    await wait(() => !q("#project-dialog[open]"), "move dialog closed");

    // On Chat, Open beside IS offered.
    await openRail();
    q('#one-list [data-chat-id="th-morning"] .chat-menu-btn').click();
    await wait(() => q('.menu[role="menu"]'), "menu on Chat");
    labels = all('.menu[role="menu"] .menu-item').map((b) => b.textContent.trim());
    check(labels.includes("Open beside"), "Open beside missing on Chat: " + labels);
    await closeMenu();

    // Fault 8: leaving Chat to Settings, the last-open chat (th-morning) still offers Open and hides Open beside.
    location.hash = "#/settings";
    await wait(() => q("#settings-guide-open"), "back on Settings");
    await openRail();
    q('#one-list [data-chat-id="th-morning"] .chat-menu-btn').click();
    await wait(() => q('.menu[role="menu"]'), "menu for last-open chat on Settings");
    labels = all('.menu[role="menu"] .menu-item').map((b) => b.textContent.trim());
    check(labels.includes("Open"), "missing Open on last-open chat from Settings: " + labels);
    check(!labels.includes("Open beside"), "Open beside offered outside Chat: " + labels);
    await closeMenu();

    // Fault 8: chats #201-#500 work in the row menu (asks for limit=500, not default 200).
    q('#one-list [data-chat-id="th-scout-250"] .chat-menu-btn').click();
    await wait(() => q('.menu[role="menu"]'), "menu for chat #250");
    all('.menu[role="menu"] .menu-item').find((b) => b.textContent.trim() === "Rename…").click();
    await wait(() => q("#project-dialog[open] #chat-rename"), "rename dialog for chat #250");
    check(seenLimit === 500, "expected limit=500, saw " + seenLimit);
    check(q("#chat-rename").value === "Scout chat 250", "wrong chat loaded: " + q("#chat-rename").value);
    q("#project-dialog").close();
    await wait(() => !q("#project-dialog[open]"), "rename dialog closed");
    return "ok";
  } finally {
    window.fetch = real;
  }
})()
