// A normal number of own chats, agents and projects beside two made-up computers. These stay in sight,
// and what is hidden is found. No SSH is used.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel), $$ = (sel, root = document) => [...root.querySelectorAll(sel)];
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("waiting for " + why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const day = 24 * 3600 * 1000, ago = days => new Date(Date.now() - days * day).toISOString();
  const overview = { format: "eva-overview-2", version: "0.27.0", web_address: null, made_at: ago(0), needs_you: 0, routines: [], sessions: [], agents: [{ id: "eva", name: "Eva" }, { id: "scout", name: "Scout" }],
    left_out: { agents: 0, routines: 0, sessions: 0, others: 0 }, can: ["look", "work", "chat"], level: "balanced", free_work: false, tools: [], others: [] };
  const row = (id, title, days, more) => ({ kind: "chat", id, agent: "eva", title, project: "", state: "idle", updated: ago(days), said: ago(days), ...more });
  const eva = (name, id, rows, more) => ({ name, id, mention: "a" + id, nicknames: [], address: "demo@192.0.2." + id, system: null, answered_at: ago(0), problem: null, overview, chats: { needs_you: 0, rows }, ...more });
  // The clock of the second one is far behind, and the chats of its other agent are older still.
  const box = eva("gpu-box", "10", [row("c1", "Plan the garden", 1), row("c2", "Compare two cameras", 2)]);
  const old = eva("studio", "11", [row("s1", "Sort the pictures", 90), ...[1, 2, 3, 4, 5, 6, 7].map(n => row("t" + n, "Scouting " + n, 120 + n, { agent: "scout" }))]);
  const own = innerHeight < 800 ? 2 : 14;
  const threads = Array.from({ length: own }, (_, i) => ({ id: "own-" + i, title: "Own chat " + (i + 1), created_at: ago(i), updated_at: ago(i), project_id: null }));
  const ownRows = threads.map(t => ({ kind: "chat", agent: "eva", id: t.id, title: t.title, project: "", updated: t.updated_at, said: t.updated_at, state: "idle" }));
  let all = [], ownAsks = [], version = 1, hears = [], afterSignOut = [];
  const base = "/api/local/other-evas", original = window.fetch, news = change => { change(); version++; hears.splice(0).forEach(go => go()); };
  let signedOut = false;
  window.fetch = async (input, opts = {}) => {
    const { pathname, search } = new URL(input, location.href);
    if (/^\/api\/dots\/[^/]+\/threads$/.test(pathname) && (opts.method || "GET") === "GET") return Response.json({ threads });
    if (pathname === "/api/local/hub") return Response.json({ ok: true });
    if (!pathname.startsWith(base)) return original(input, opts);
    if (pathname !== base) return Response.json(all[0]);
    const params = new URLSearchParams(search);
    if (signedOut) afterSignOut.push(search);
    if (Number(params.get("seen")) === version) {
      if (signedOut && !params.get("mine")) {
        return Response.json({ version, here: { mark: "m" + version, rows: ownRows, more: 0, asks: ownAsks, archived: false, used: { routines: false, agents: false, build: false } } });
      }
      await new Promise((go, stop) => {
        hears.push(go);
        opts.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError")));
      });
    }
    return Response.json({ computers: all, groups: { order: [], folded: [] }, left_out: [], version, ask_again_seconds: 180,
      here: { mark: "m" + version, rows: ownRows, more: 0, asks: ownAsks, archived: false, used: { routines: false, agents: false, build: false } } });
  };
  const phone = innerWidth <= 860;
  const hub = () => $("#one-list .hub");
  const group = name => $$(".hub-group", hub()).find(one => one.getAttribute("aria-label") === name);
  const titles = name => $$(".hub-rows .list-name", group(name)).map(one => one.textContent);
  const seen = () => $$(".chat-threads-list .chat-thread-item", group("This computer")).filter(one => one.checkVisibility()).map(one => $(".list-name", one).textContent);
  const ours = () => seen().filter(one => one.startsWith("Own chat"));
  try {
    // Another computer that waits is told on every page, and the button counts all computers together.
    location.hash = "#/agents";
    news(() => { all = [{ ...box, chats: { needs_you: 1, rows: [row("c3", "May I?", 0, { state: "needs_you" }), ...box.chats.rows] } }, old]; });
    const { forgetEva, redraw } = await import("/ui/other-evas.js");
    forgetEva("");
    await wait(() => !$("#chat-threads-badge").hidden && $("#chat-threads-badge").textContent === "1 needs you", "the mark on another page: " + $("#chat-threads-badge")?.textContent);
    if (phone) {
      await wait(() => $("#chat-threads-btn").getClientRects().length, "the button for the chats");
      const mark = $("#chat-threads-badge").getBoundingClientRect(), button = $("#chat-threads-btn").getBoundingClientRect();
      check(mark.width && mark.left >= button.left && mark.right <= button.right && mark.top >= button.top && mark.bottom <= button.bottom, "the mark stands in its button");
    } else {
      check($(".hub-asks", hub())?.checkVisibility() && $(".hub-asks", hub()).textContent.includes("gpu-box"), "what waits on another computer stands beside every page");
    }
    news(() => { ownAsks = [{ kind: "chat", agent: "eva", id: "own-0", title: "Own chat 1", text: "Run check?" }]; });
    await wait(() => $("#chat-threads-badge").textContent === "2 need you", "counts all computers together: " + $("#chat-threads-badge")?.textContent);
    news(() => { ownAsks = []; all = [box, old]; });
    await wait(() => !$(".hub-asks", hub()) && $("#chat-threads-badge").hidden, "the mark goes");

    location.hash = "#/";
    await wait(() => $("#chat-input"), "chat page");
    if (phone) {
      (await wait(() => $("#chat-threads-btn").checkVisibility() && $("#chat-threads-btn"), "the button for the list")).click();
      await wait(() => document.body.dataset.rail === "over" && hub().checkVisibility(), "the drawer opens");
    }
    await wait(() => hub() && $$(".hub-group", hub()).length === 3 && ours().length && $('[data-key="fold listProjects"]', hub()), "the groups");
    // The heads of all computers are in the window, however much this one has.
    check(ours().length === Math.min(own, 7), "the newest few of this computer: " + seen());
    if (!phone) for (const name of ["gpu-box", "studio"]) {
      const place = $(".hub-head", group(name)).getBoundingClientRect();
      const list = $("#one-list").getBoundingClientRect(), end = Math.min(innerHeight, list.bottom);
      check(place.bottom <= end, name + " is out of sight: " + Math.round(place.bottom) + " of " + Math.round(end));
    }
    check($(".hub-head .hub-state", group("gpu-box")).textContent === "●Connected", "the head says how the computer stands");
    check($(".hub-row", group("gpu-box")) && !$(".hub-row.is-away", group("gpu-box")), "the chats of a computer that answers are not grey");
    if (own > 7) {
      const local = $(".chat-threads-list", group("This computer"));
      const more = () => $('[data-key="more here"]', local);
      if (!phone) more().focus();
      more().click();
      check(ours().length === own, "all of them");
      if (!phone) {
        const box = local.getBoundingClientRect(), button = more().getBoundingClientRect();
        check(document.activeElement === more() && button.top >= box.top - 1 && button.bottom <= box.bottom + 1, "Less is focused and in sight");
        local.scrollTop = local.scrollHeight;
        const top = local.scrollTop;
        redraw();
        check(local.scrollTop === top && document.activeElement === more(), "redrawing the computers lost the scroll position or focus");
      }
      more().click();
      check(ours().length === 7, "and fewer again");
    }

    // Chats of another agent there can be opened, however old they are.
    const key = '[data-key="11 agent scout"]';
    if (!$(key, hub())) $('[data-key="more 11"]', hub()).click();
    $(key, hub()).click();
    check(titles("studio").filter(one => one.startsWith("Scouting")).length === 5, "the newest five of it: " + titles("studio"));
    check($('[data-key="more 11 agent scout"]', hub()), "and a way to the others");

    // Search looks everywhere, also in what is hidden.
    $("#cmd-palette-btn").click();
    const find = await wait(() => $("#cmd-palette").open && $("#cmd-palette-input"), "search box");
    const type = text => { find.focus(); find.value = text; find.dispatchEvent(new Event("input", { bubbles: true })); };
    const hit = text => $$('#cmd-palette-list [role="option"]').find(one => $(".palette-item-label", one)?.textContent === text);
    const groupOf = node => { for (let p = node?.previousElementSibling; p; p = p.previousElementSibling) if (p.matches(".palette-group")) return p.textContent; return ""; };
    type("cameras");
    check(groupOf(hit("Compare two cameras")) === "On gpu-box" && !$$("#cmd-palette-list .palette-group").some(g => g.textContent === "On studio"), "a chat of another computer: " + $("#cmd-palette-list").textContent);
    check(document.activeElement === find, "the field keeps the focus");
    type("scouting 7");
    check(groupOf(hit("Scouting 7")) === "On studio", "one that is folded away");
    if (own > 7) { type("own chat 13"); check(groupOf(hit("Own chat 13")) === "Chats", "a hidden one of this computer"); }
    type("no such words");
    await wait(() => $("#cmd-palette-list").textContent.includes("Nothing with “no such words”"), "nothing fits");
    check(hit("Ask Eva in a new chat") && $$('#cmd-palette-list [role="option"]').length === 1, "only Ask Eva when nothing fits");
    find.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await wait(() => !$("#cmd-palette").open, "search closes");

    // Away goes before what waited there.
    news(() => { all = [{ ...box, problem: { code: "not_reachable", text: "gpu-box did not answer." }, overview: { ...overview, needs_you: 1 }, chats: null }, old]; });
    await wait(() => $(".hub-state", group("gpu-box")).textContent.includes("Away"), "it is away");
    news(() => { all = [{ ...all[0], chats: box.chats }, old]; });
    await wait(() => $(".hub-row", group("gpu-box")), "its chats stay");
    check($$(".hub-row", group("gpu-box")).every(one => one.classList.contains("is-away")), "and are grey");

    // Sign-out empties the last person's computers and More state, and the next sign-in asks for a full answer.
    if (own > 7 && $('[data-key="more here"]', hub())?.textContent === "More") $('[data-key="more here"]', hub()).click();
    if ($('[data-key="more 11"]', hub())?.textContent === "More") $('[data-key="more 11"]', hub()).click();
    // Same hub version, fewer computers for the next person.
    all = [old];
    signedOut = true;
    $("#signout-btn").click();
    await wait(() => !$("#signin-view").hidden, "sign-in screen");
    const oe = await import("/ui/other-evas.js");
    check(!oe.known().length && oe.mine() === null && oe.groupOrder().join(",") === "" && !oe.missing("10"), "last person's computers stayed after sign-out");
    $("#signin-token").value = "demo-token-for-this-test";
    $("#signin-submit").click();
    await wait(() => $("#signin-view").hidden && afterSignOut.length > 0 && group("studio"), "next person signed in");
    const wish = new URLSearchParams(afterSignOut[0]);
    check(wish.get("seen") === "0" && wish.get("mine") === "" && !wish.has("every"), "next request was not a full wish: " + afterSignOut[0]);
    check(!group("gpu-box"), "previous person's gpu-box leaked");
    check($('[data-key="more 11"]', hub())?.textContent === "More", "other computer More stayed Less");
    if (own > 7) check($('[data-key="more here"]', hub())?.textContent === "More", "own More stayed Less");
    return "ok";
  } catch (error) {
    return String(error.stack || error);
  } finally {
    window.fetch = original;
  }
})()
