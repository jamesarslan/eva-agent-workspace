// The one list beside every page: what waits on top and only once, chats and Work together by day,
// More and Less, pinned chats, folded projects, row menus, opening a row, working stays put, new answer.
(async () => {
  const q = (s, root = document) => root.querySelector(s);
  const all = (s, root = document) => [...root.querySelectorAll(s)];
  const check = (ok, message) => { if (!ok) throw Error(innerWidth + "px: " + message); };
  const wait = async (fn, label) => {
    const end = Date.now() + 10000;
    while (!fn()) {
      if (Date.now() > end) throw Error(innerWidth + "px timeout: " + label + "\n" + (q("#one-list")?.innerText || "").slice(0, 600));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const phone = innerWidth <= 860;
  const openDrawer = async () => {
    if (!phone || document.body.dataset.rail === "over") return;
    await wait(() => q("#chat-threads-btn") && !q("#chat-threads-btn").hidden, "Chats button");
    q("#chat-threads-btn").click();
    await wait(() => document.body.dataset.rail === "over", "drawer open");
  };
  const closeDrawer = async () => {
    if (!phone || document.body.dataset.rail !== "over") return;
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await wait(() => document.body.dataset.rail === "away", "drawer closed");
  };

  // Build rows with browser-local dates so Today, Yesterday and Earlier always match.
  const now = new Date();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const at = (ms) => new Date(ms).toISOString();
  const earlier = (n) => at(today - (n + 2) * 24 * 3600 * 1000);
  const asks = [
    { kind: "chat", agent: "forge", id: "th-forge-1", title: "Build checks", text: "Run cargo clean?" },
    { kind: "session", agent: "claude", id: "ws_demo1", title: "API migration", text: "Approve test run" },
  ];
  let rows = [
    { kind: "chat", agent: "forge", id: "th-forge-1", title: "Build checks", project: "", updated: at(today + 70000), said: at(today + 70000), state: "needs_you" },
    { kind: "session", agent: "claude", id: "ws_demo1", title: "API migration", project: "example-api", updated: at(today + 65000), said: at(today + 65000), state: "needs_you" },
    { kind: "chat", agent: "eva", id: "th-main", title: "General", project: "", updated: at(today + 60000), said: at(today + 60000), state: "idle" },
    { kind: "session", agent: "claude", id: "ws_work1", title: "Refactor router", project: "notes-app", project_id: "p_notes", updated: "", said: at(today + 50000), state: "running" },
    { kind: "chat", agent: "eva", id: "th-morning", title: "Morning check-in", project: "demo-repo", project_id: "p_demo", updated: "2026-12-03T08:22:00Z", said: at(today + 40000), state: "idle" },
    { kind: "chat", agent: "scout", id: "th-scout-1", title: "Repository health", project: "", updated: "2026-12-02T14:12:00Z", said: at(today + 30000), state: "idle" },
    { kind: "session", agent: "omp", id: "ws_demo2", title: "Docs cleanup", project: "notes-app", project_id: "p_notes", updated: "2026-12-03T08:00:00Z", said: at(today - 3600000), state: "idle" },
    { kind: "chat", agent: "builder", id: "th-builder-1", title: "Settings page refactor", project: "web-app", project_id: "p_web", updated: "2026-12-03T11:30:00Z", said: at(today - 7200000), state: "idle" },
    ...Array.from({ length: 14 }, (_, i) => ({
      kind: "chat", agent: "eva", id: "th-old-" + (i + 1), title: "Earlier chat " + (i + 1), project: "",
      updated: earlier(i + 1), said: earlier(i + 1), state: "idle",
    })),
  ];

  // Fake /api/local/other-evas with proper long-poll hold on repeat calls.
  const real = window.fetch;
  let seq = 1, mark = "list-1", seenMark = "", hears = [], archived = false;
  const push = (change) => {
    change();
    seq += 1;
    mark = "list-" + seq;
    hears.splice(0).forEach((go) => go());
  };
  window.fetch = async (input, init = {}) => {
    const url = new URL(String(input.url || input), location.href);
    if (url.pathname !== "/api/local/other-evas" || (init.method || "GET") !== "GET") return real(input, init);
    seenMark = url.searchParams.get("mine") || "";
    if (url.searchParams.get("seen") === String(seq) && seenMark === mark) {
      await new Promise((go, stop) => {
        hears.push(go);
        init.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError")));
      });
    }
    return Response.json({
      version: seq, computers: [], left_out: [], groups: { order: [], folded: [] }, ask_again_seconds: 180,
      here: { mark, rows, more: 0, asks, archived, used: { routines: false, agents: true, build: false } },
    });
  };

  try {
    const { refreshMine } = await import("/ui/other-evas.js");
    refreshMine();
    await wait(() => q('#one-list [data-key="ask chat forge th-forge-1"]') && q('#one-list [data-key="fold listProjects"]'), "list and projects");

    // Desktop stands beside the page; phone starts away with the badge and opens as a drawer.
    if (phone) {
      check(document.body.dataset.rail === "away", "phone starts away: " + document.body.dataset.rail);
      await wait(() => q("#chat-threads-badge")?.textContent === "2 need you", "badge: " + q("#chat-threads-badge")?.textContent);
      await openDrawer();
    } else {
      check(document.body.dataset.rail === "in", "desktop starts in: " + document.body.dataset.rail);
      check(q("#chat-threads-btn").hidden, "Chats button hidden on desktop");
    }
    check(document.documentElement.scrollWidth <= innerWidth + 1, "sideways scroll");

    // Needs you on top with what is asked, and each waiting item appears only once.
    const asksSection = q("#one-list .hub-asks");
    check(asksSection && q(".list-day.is-asks", asksSection)?.textContent.replace(/\s+/g, " ").trim() === "Needs you2", "Needs you heading: " + asksSection?.innerText);
    const askChat = q('[data-key="ask chat forge th-forge-1"]', asksSection);
    const askWork = q('[data-key="ask session claude ws_demo1"]', asksSection);
    check(askChat?.dataset.live === "needs" && q("small", askChat)?.textContent === "Run cargo clean?", "asked chat");
    check(askWork?.dataset.live === "needs" && q("small", askWork)?.textContent === "Approve test run", "asked session");
    check(!q('#one-list [data-key="chat forge th-forge-1"]') && !q('#one-list [data-key="session claude ws_demo1"]'), "waiting rows repeated below");

    // Chats and Work sessions together by day, with the open row marked and working in place.
    const mainList = q("#one-list > .hub .chat-threads-list");
    const dayHeadings = () => all(":scope > .list-day", mainList).map((n) => n.firstChild.textContent.trim());
    const mainKeys = () => all(":scope > .chat-thread-row > a.chat-thread-item", mainList).map((a) => a.dataset.key);
    check(dayHeadings().join(",") === "Today,Yesterday,Earlier", "day groups: " + dayHeadings());
    check(q(".list-working", mainList)?.textContent === "1 working", "the first heading says how much is at work");
    const asksBox = asksSection.getBoundingClientRect(), todayBox = q(":scope > .list-day", mainList).getBoundingClientRect();
    check(asksBox.bottom <= todayBox.top + 1, "Needs you stands above Today");
    const keys = mainKeys();
    const expectedTodayAndYday = [
      "chat eva th-main", "session claude ws_work1", "chat eva th-morning", "chat scout th-scout-1",
      "session omp ws_demo2", "chat builder th-builder-1",
    ];
    check(keys.slice(0, 6).join() === expectedTodayAndYday.join(), "chats and Work order: " + keys.slice(0, 6));
    check(q('#one-list [data-key="chat scout th-scout-1"] small')?.textContent === "Scout", "other agent name");
    check(q('#one-list [data-key="chat eva th-main"]').classList.contains("is-active") && q('#one-list [data-key="chat eva th-main"]').getAttribute("aria-current") === "true", "open row marked");

    // Working row stays at its place even when its updated time moves ahead of newer rows.
    const workRow = () => q('#one-list [data-key="session claude ws_work1"]');
    check(workRow().dataset.live === "answering" && q(".list-word", workRow())?.textContent === "working", "working state");
    push(() => {
      rows = rows.map((r) => r.id === "ws_work1" ? { ...r, updated: at(today + 120000) } : r);
    });
    await wait(() => seenMark === mark, "working row update applied");
    check(mainKeys().indexOf("session claude ws_work1") === 1, "working row jumped: " + mainKeys().slice(0, 4));
    check(workRow().dataset.live === "answering" && q(".list-word", workRow())?.textContent === "working", "still working");

    // More and Less.
    const moreBtn = () => q('#one-list button.agent-chats-more[data-key="more here"]');
    check(moreBtn()?.textContent === "More" && moreBtn().getAttribute("aria-expanded") === "false", "More button");
    check(keys.length === 16 && !q('#one-list [data-key="chat eva th-old-14"]'), "starts with 16 rows: " + keys.length);
    moreBtn().click();
    await wait(() => q('#one-list [data-key="chat eva th-old-14"]'), "More opens all");
    check(moreBtn()?.textContent === "Less" && moreBtn().getAttribute("aria-expanded") === "true", "Less button");
    moreBtn().click();
    await wait(() => !q('#one-list [data-key="chat eva th-old-14"]'), "Less folds back");
    check(moreBtn()?.textContent === "More" && mainKeys().length === 16, "back to 16");

    // Row menu and a pinned chat.
    const pinMenuBtn = q('#one-list [data-chat-id="th-old-1"] .chat-menu-btn');
    pinMenuBtn.click();
    await wait(() => q('.menu[role="menu"]'), "chat row menu");
    const menuLabels = all('.menu[role="menu"] .menu-item').map((b) => b.textContent.trim());
    check(menuLabels.includes("Open") && menuLabels.includes("Pin") && menuLabels.includes("Archive") && menuLabels.includes("Delete"), "row menu items: " + menuLabels);
    all('.menu[role="menu"] .menu-item').find((b) => b.textContent.trim() === "Pin").click();
    await wait(() => dayHeadings()[0] === "Pinned", "Pinned group");
    check(mainKeys()[0] === "chat eva th-old-1" && mainKeys().filter((k) => k === "chat eva th-old-1").length === 1, "pinned once on top");
    check(document.activeElement?.id === "list-menu-th-old-1" && document.activeElement?.dataset.key === "menu chat eva th-old-1", "focus lost after pinning: " + document.activeElement?.outerHTML);
    // Session row menu opens too: live idle sessions disable Archive and Delete until ended.
    q('#one-list [data-list-session="ws_demo2"] .chat-menu-btn').click();
    await wait(() => q('.menu[role="menu"]'), "session row menu");
    const sessionItem = (label) => all('.menu[role="menu"] .menu-item').find((b) => b.textContent.trim() === label);
    check(sessionItem("Rename…"), "session menu items");
    check(sessionItem("Archive")?.getAttribute("aria-disabled") === "true" && sessionItem("Delete…")?.getAttribute("aria-disabled") === "true", "live idle session enabled archive/delete");
    q('.menu[role="menu"]').dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await wait(() => !q('.menu[role="menu"]'), "session menu closed");
    push(() => { rows = rows.map((r) => r.id === "ws_demo2" ? { ...r, state: "ended" } : r); });
    await wait(() => seenMark === mark && q('#one-list [data-list-session="ws_demo2"]')?.dataset.liveSession === undefined, "ended session applied");
    q('#one-list [data-list-session="ws_demo2"] .chat-menu-btn').click();
    await wait(() => q('.menu[role="menu"]'), "ended session menu");
    check(!sessionItem("Archive")?.hasAttribute("aria-disabled") && !sessionItem("Delete…")?.hasAttribute("aria-disabled"), "ended session disabled archive/delete");
    q('.menu[role="menu"]').dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await wait(() => !q('.menu[role="menu"]'), "ended session menu closed");

    // Projects start folded and unfold with their project groups, unique keys/ids, and preserved focus.
    const projFold = () => q('#one-list .hub-line[data-key="fold listProjects"]');
    check(projFold()?.getAttribute("aria-expanded") === "false" && !q("#one-list .proj-group"), "Projects folded");
    projFold().click();
    await wait(() => q('#one-list .proj-group[data-group="p_demo"]') && q("#side-add-project"), "Projects open");
    check(projFold().getAttribute("aria-expanded") === "true", "Projects expanded");
    check(q('#one-list .proj-group[data-group="p_demo"] [data-key="proj chat eva th-morning"]'), "project group has its chat");
    push(() => { archived = true; });
    await wait(() => q("#one-list .chat-archive summary"), "archive summary");
    const ids = all("#one-list [id]").map((n) => n.id);
    check(new Set(ids).size === ids.length, "duplicate ids in #one-list: " + ids);
    const dkeys = all("#one-list [data-key]").map((n) => n.dataset.key);
    check(new Set(dkeys).size === dkeys.length, "duplicate data-keys in #one-list: " + dkeys);
    check(all("#one-list button, #one-list a, #one-list summary").every((n) => n.dataset.key), "control without data-key");
    for (const [sel, label] of [
      ['#one-list .proj-group[data-group="p_demo"] #proj-menu-th-morning', "project row menu"],
      ['#one-list .proj-group[data-group="p_demo"] .proj-toggle', "project toggle"],
      ['#one-list #ask-menu-th-forge-1', "asks menu"],
      ['#one-list .chat-archive summary', "archive summary"],
    ]) {
      const target = q(sel);
      check(target, "missing " + label);
      const key = target.dataset.key;
      target.focus();
      push(() => { rows = [...rows]; });
      await wait(() => seenMark === mark, "redraw for " + label);
      check(document.activeElement?.dataset.key === key, "focus lost on redraw for " + label + ": " + document.activeElement?.outerHTML);
    }
    projFold().click();
    await wait(() => !q("#one-list .proj-group"), "Projects folded again");

    // A press opens a chat row and marks it active; another row whose answer came says "new answer".
    q('#one-list [data-key="chat eva th-morning"]').click();
    await wait(() => q(".chat-thread")?.innerText.includes("What finished overnight?"), "Morning check-in opened");
    if (phone) await wait(() => document.body.dataset.rail === "away", "drawer closes after press");
    await openDrawer();
    check(q('#one-list [data-key="chat eva th-morning"]').classList.contains("is-active") && !q('#one-list [data-key="chat eva th-main"]').classList.contains("is-active"), "active mark moved");

    const replyRow = () => q('#one-list [data-key="chat scout th-scout-1"]');
    check(replyRow().dataset.live !== "new" && !q(".list-word", replyRow()), "no new answer yet");
    push(() => {
      rows = rows.map((r) => r.id === "th-scout-1" ? { ...r, updated: at(today + 180000) } : r);
    });
    await wait(() => replyRow()?.dataset.live === "new" && q(".list-word", replyRow())?.textContent === "new answer", "new answer badge");
    replyRow().click();
    await wait(() => q("#chat-input")?.getAttribute("aria-label") === "Message Scout", "Scout chat opened");
    if (phone) await wait(() => document.body.dataset.rail === "away", "drawer closes for Scout");
    await openDrawer();
    check(replyRow().classList.contains("is-active") && replyRow().dataset.live !== "new" && !q(".list-word", replyRow()), "new answer clears once opened");

    // A press opens a Work session row and marks it active.
    q('#one-list [data-key="session omp ws_demo2"]').click();
    await wait(() => location.hash === "#/work/s/ws_demo2", "Work session opened");
    if (phone) await wait(() => document.body.dataset.rail === "away", "drawer closes for Work");
    await openDrawer();
    await wait(() => q('#one-list [data-key="session omp ws_demo2"]')?.classList.contains("is-active"), "Work row marked active");
    check(!q('#one-list [data-key="chat scout th-scout-1"]').classList.contains("is-active"), "previous chat unmarked");
    await closeDrawer();

    // The list stays beside #/settings and #/today.
    for (const [hash, ready] of [["#/settings", () => q("#settings-pages-panel")], ["#/today", () => q(".view.today")]]) {
      location.hash = hash;
      await wait(ready, "page " + hash);
      if (phone) {
        await openDrawer();
        check(q('#one-list [data-key="ask chat forge th-forge-1"]') && q('#one-list [data-key="chat eva th-morning"]'), "list in drawer on " + hash);
        await closeDrawer();
      } else {
        check(document.body.dataset.rail === "in" && q("#rail").getBoundingClientRect().width >= 200, "rail beside " + hash);
        check(q('#one-list [data-key="ask chat forge th-forge-1"]') && q('#one-list [data-key="chat eva th-morning"]'), "list beside " + hash);
      }
    }

    // Archiving a local chat while viewing another computer shows #studio-flash above the phone drawer without closing it.
    location.hash = "#/there/10/chat/c1/eva";
    await wait(() => location.hash === "#/there/10/chat/c1/eva", "there route");
    await openDrawer();
    q('#one-list [data-chat-id="th-scout-1"] .chat-menu-btn').click();
    await wait(() => q('.menu[role="menu"]'), "scout row menu");
    all('.menu[role="menu"] .menu-item').find((b) => b.textContent.trim() === "Archive").click();
    await wait(() => q("#studio-flash .studio-action"), "Undo toast on #/there/");
    const undoBtn = q("#studio-flash .studio-action");
    const box = undoBtn.getBoundingClientRect();
    check(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2) === undoBtn, "Undo toast buried behind rail");
    undoBtn.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    if (phone) check(document.body.dataset.rail === "over", "pointerdown on toast closed phone drawer");
    undoBtn.click();
    await wait(() => !q("#studio-flash"), "Undo toast dismissed");
    return "ok";
  } finally {
    window.fetch = real;
  }
})()
