// Pins, folded projects and Search in the one list, without duplicate rows.
(async () => {
  const q = (sel, root = document) => root.querySelector(sel);
  const all = (sel, root = document) => [...root.querySelectorAll(sel)];
  const check = (v, msg) => { if (!v) throw new Error(msg); };
  const wait = async (probe, why) => {
    const until = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > until) throw new Error("waiting for " + why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const projects = [
    { id: "p", name: "Gallery", folder: "/home/user/Gallery", shown: true },
    { id: "p_empty", name: "Sketches", folder: "/home/user/sketches/5", shown: true },
  ];
  const baseTime = Date.now();
  const threads = Array.from({ length: 10 }, (_, n) => {
    const at = new Date(baseTime - n * 60000).toISOString();
    return {
      id: "t" + n, title: n < 9 ? "Thread " + n : "Marble",
      project_id: n === 9 ? "p" : null, project: n === 9 ? "Gallery" : "",
      created_at: at, updated_at: at,
    };
  });
  let markSeq = 1, reads = 0, openedPinned = false;
  const original = window.fetch;
  const listHere = () => ({
    mark: "hist-" + markSeq,
    rows: threads.map(t => ({
      kind: "chat", agent: "eva", id: t.id, title: t.title,
      project: t.project, project_id: t.project_id,
      state: "idle", updated: t.updated_at, said: t.updated_at,
    })),
    more: 0, asks: [], archived: false, used: {},
  });
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    const method = opts.method || "GET";
    if (u.origin !== location.origin) throw new Error("external request");
    if (u.pathname === "/api/local/projects" && method === "GET") return Response.json({ projects });
    if (u.pathname === "/api/dots/eva/threads" && method === "GET") return Response.json({ threads });
    if (u.pathname === "/api/dots/eva/messages" && method === "GET") {
      if (u.searchParams.get("thread_id") === "t9") openedPinned = true;
      return Response.json({ dot_id: "eva", thread_id: u.searchParams.get("thread_id") || "", messages: [] });
    }
    if (u.pathname === "/api/local/other-evas" && method === "GET") {
      const h = listHere();
      if (u.searchParams.get("mine") === h.mark) {
        await new Promise((resolve, reject) => {
          const timer = setTimeout(resolve, 25000);
          opts.signal?.addEventListener("abort", () => { clearTimeout(timer); reject(new DOMException("", "AbortError")); }, { once: true });
        });
        return Response.json({ version: 1, computers: [], ask_again_seconds: 180 });
      }
      reads++;
      return Response.json({ version: 1, here: h, computers: [], ask_again_seconds: 180 });
    }
    if (u.pathname === "/api/search" && method === "POST") {
      const term = (JSON.parse(opts.body).q || "").toLowerCase();
      const found = threads
        .filter(t => (t.title + " " + t.project).toLowerCase().includes(term))
        .map(t => ({ kind: "chat", agent: "eva", id: t.id, title: t.title, project: t.project, at: t.updated_at, by: "eva", line: "Notes about " + t.title }));
      return Response.json({ found, more: false });
    }
    return original.call(window, url, opts);
  };
  const openRail = async () => {
    if (document.body.dataset.rail === "away") {
      q("#chat-threads-btn").click();
      await wait(() => document.body.dataset.rail === "over", "the list");
    }
  };
  const foldBtn = () => q('#one-list [data-key="fold listProjects"]');
  const togglePin = async (label) => {
    const btn = await wait(() => q('#one-list [data-chat-id="t9"] .chat-menu-btn'), "menu button for Marble");
    btn.click();
    const item = await wait(() => all(".menu .menu-item").find(b => b.textContent.trim() === label), label + " menu item");
    item.click();
  };
  const listLabels = () => all("#one-list .list-day").map(n => n.textContent.trim());
  const topRows = () => all("#one-list > .hub .chat-threads-list > .chat-thread-row");
  try {
    const { forgetMine, refreshMine } = await import("/ui/other-evas.js");
    forgetMine();
    location.hash = "#/";
    await openRail();
    await wait(() => q('#one-list [data-chat-id="t9"]') && foldBtn(), "the list and Projects fold");

    // No duplicates while Projects is folded; Projects opens with both populated and empty folders.
    check(all("#one-list .chat-thread-item").length === 10, "duplicate history: " + all("#one-list .chat-thread-item").length);
    check(foldBtn().getAttribute("aria-expanded") === "false" && !q("#one-list .proj-group"), "Projects started open");
    foldBtn().click();
    await wait(() => q('#one-list .proj-group[data-group="p"]') && q('#one-list .proj-group[data-group="p_empty"]'), "project groups");
    check(q('#one-list .proj-group[data-group="p_empty"]').innerText.includes("Sketches"), "empty project disappeared");
    const gallery = q('#one-list .proj-group[data-group="p"]');
    if (gallery.dataset.folded === "true") q(".proj-toggle", gallery).click();
    check(all(".chat-thread-item", gallery).length === 1 && q('[data-chat-id="t9"]', gallery), "wrong project chats");
    foldBtn().click();
    await wait(() => !q("#one-list .proj-group"), "collapsed Projects");
    check(all("#one-list .chat-thread-item").length === 10, "wrong count after folding Projects");

    // Pinning moves the chat under Pinned without duplicating or opening it, and keeps focus.
    openedPinned = false;
    await togglePin("Pin");
    await wait(() => listLabels()[0] === "Pinned", "Pinned group");
    check(!openedPinned, "opened a chat when pinning");
    check(all("#one-list .chat-thread-item").length === 10, "pin duplicated a row");
    check(topRows()[0].dataset.chatId === "t9", "pin not moved to top");
    check(document.activeElement?.id === "list-menu-t9", "lost focus while pinning");

    // The pin survives a list re-render.
    const before = reads;
    markSeq++;
    refreshMine();
    await wait(() => reads > before, "refreshed list");
    check(listLabels()[0] === "Pinned" && topRows()[0].dataset.chatId === "t9" &&
      all("#one-list .chat-thread-item").length === 10, "lost pin after re-render");

    // Search finds the pinned chat by project and title without duplicating server results.
    q("#cmd-palette-btn").click();
    const input = await wait(() => q("#cmd-palette[open] #cmd-palette-input"), "Search");
    const search = async (text) => {
      input.value = text;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await wait(() => !q("#cmd-palette-list .palette-note")?.textContent.includes("Looking") &&
        (!text || q("#cmd-opt-ask-eva")), "search results for " + text);
    };
    const chatOptions = () => all('#cmd-palette-list [role="option"]').filter(o => o.id.startsWith("cmd-opt-chat-"));
    await search("gallery");
    check(chatOptions().length === 1 && chatOptions()[0].textContent.includes("Marble") &&
      chatOptions()[0].textContent.includes("Gallery"), "pinned project not searchable once");
    await search("thread");
    check(chatOptions().length === 9 && !chatOptions().some(o => o.textContent.includes("Marble")), "wrong matches for thread");
    await search("marble");
    check(chatOptions().length === 1 && chatOptions()[0].textContent.includes("Marble"), "wrong matches for marble");
    await search("nothing here");
    check(!chatOptions().length && q("#cmd-palette-list").textContent.includes("Nothing with") &&
      q("#cmd-opt-ask-eva"), "wrong empty search result");
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await wait(() => !q("#cmd-palette[open]"), "Search closed");

    // Unpinning removes Pinned and returns Marble to its day group without duplicates.
    await openRail();
    await togglePin("Unpin");
    await wait(() => !listLabels().includes("Pinned"), "Pinned group removed");
    check(all("#one-list .chat-thread-item").length === 10 && q('#one-list [data-chat-id="t9"]'), "unpin lost or duplicated chat");

    // Re-opening Projects keeps the project's chat and empty project intact across redraws.
    foldBtn().click();
    await wait(() => q('#one-list .proj-group[data-group="p"] [data-chat-id="t9"]') &&
      q('#one-list .proj-group[data-group="p_empty"]'), "Projects restored");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
