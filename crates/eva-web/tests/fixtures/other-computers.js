// The side bar with four made-up computers: one that shows its chats, an older Eva that shows only
// its sessions, one that is away and one that wants a new sign-in. No SSH is used.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel), $$ = (sel, root = document) => [...root.querySelectorAll(sel)];
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("waiting for " + why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const base = "/api/local/other-evas", hour = 3600000, now = Date.now(), ago = ms => new Date(now - ms).toISOString();
  const row = (id, title, hours, more) => ({ kind: "chat", id, agent: "eva", title, project: "", state: "idle", updated: ago(hours * hour), said: ago(hours * hour), ...more });
  const overview = { format: "eva-overview-2", version: "0.26.0", web_address: null, made_at: ago(0), needs_you: 0, routines: [], sessions: [],
    agents: [{ id: "eva", name: "Eva" }, { id: "scout", name: "Scout" }], left_out: { agents: 0, routines: 0, sessions: 0, others: 0 },
    can: ["look", "work", "chat"], level: "balanced", free_work: false, tools: [], others: [] };
  const eva = (name, id, more) => ({ name, id, mention: "a" + id, nicknames: [], address: "demo@192.0.2." + id, system: null, answered_at: ago(0), problem: null, overview, chats: null, ...more });
  const rude = "<img src=x onerror=alert(1)> " + "long title ".repeat(9);
  const secret = "The whole prompt of a program that somebody started there";
  const other = n => ({ id: "o" + n, program: n % 2 ? "OMP" : "Claude Code", project: n ? "demo-repo" : "", session: null, title: secret, last_wrote: ago(0), service: false, screen: n === 1 });
  const box = eva("gpu-box", "10", { chats: { needs_you: 1, rows: [row("c1", rude, 1), row("c2", "Second", 2), row("c3", "Third", 3), row("s4", "Fourth", 4, { kind: "session", agent: "Claude Code", project: "demo-repo", state: "running" }),
    row("c5", "Fifth", 5, { updated: ago(0) }), row("c6", "Sixth", 6), row("c7", "It asks", 7, { state: "needs_you" }), row("c8", "Long ago", 24 * 30), row("d1", "Scouting", 2, { agent: "scout" }), row("d2", "More scouting", 3, { agent: "scout" })] },
    overview: { ...overview, others: [0, 1, 2, 3].map(other).concat({ ...other(4), program: "Hermes", service: true }) } });
  const old = eva("build-node", "11", { overview: { ...overview, can: ["look", "work"], sessions: [{ id: "ws_1", agent: "Tester", project: "", state: "idle", title: "Run the tests" }] } });
  const gone = eva("laptop", "12", { answered_at: ago(3 * hour), problem: { code: "not_reachable", text: "laptop did not answer." }, chats: { needs_you: 0, rows: [row("l1", "On the way", 4)] } });
  const locked = eva("studio", "13", { problem: { code: "not_signed_in", text: "studio did not accept the key." }, chats: { needs_you: 0, rows: [] } });
  let all = [], groups = { order: [], folded: [] }, version = 1, hears = [];
  const puts = [], asked = [], original = window.fetch, news = change => { change(); version++; hears.splice(0).forEach(go => go()); };
  window.fetch = async (input, opts = {}) => {
    const { pathname, search, origin } = new URL(input, location.href), body = opts.body ? JSON.parse(opts.body) : null;
    if (origin !== location.origin) throw new Error("external request");
    if (pathname === "/api/local/hub") { puts.push(body); groups = body; return Response.json({ ok: true }); }
    if (!pathname.startsWith(base)) return original(input, opts);
    if (pathname !== base) { const path = decodeURIComponent(pathname.slice(base.length)).replace(/id:(\d+)/, (_, id) => all.find(e => e.id === id).name); asked.push([path, body]); return pathname.endsWith("/look") ? Response.json(body.do === "screen_text" ? { text: "first line\n<b>bold</b>" } : { sessions: [], next: null }) : Response.json(all.find(e => path.endsWith("/" + e.name))); }
    if (Number(new URLSearchParams(search).get("seen")) === version) await new Promise((go, stop) => {
      hears.push(go);
      opts.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError")));
    });
    return Response.json({ computers: all, groups, version, ask_again_seconds: 180,
      here: { mark: "m" + version, rows: [], more: 0, asks: [], archived: false, used: { routines: false, agents: false, build: false } } });
  };
  const words = node => node.textContent.replace(/\s+/g, " ").trim();
  const hub = () => $("#one-list .hub");
  const group = name => $$(".hub-group", hub()).find(one => one.getAttribute("aria-label") === name);
  const names = () => $$(".hub-group", hub()).map(one => one.getAttribute("aria-label")).join();
  const rows = name => $$(".hub-rows > .chat-thread-row > .hub-row .list-name", group(name)).map(one => one.textContent);
  const state = name => words($(".hub-state", group(name)));
  const fold = name => $(".hub-fold", group(name));
  try {
    (await import("/ui/other-evas.js")).forgetEva("");
    // One computer: nothing new.
    location.hash = "#/";
    await wait(() => hub(), "the list");
    await wait(() => hears.length, "the page waits for news with one request");
    check($$(".hub-group", hub()).length === 1 && !$(".hub-head", hub()), "a head without another computer");
    const phone = innerWidth <= 860;

    news(() => { all = [box, old, gone, locked]; });
    if (phone) {
      $("#chat-threads-btn").click();
      await wait(() => document.body.dataset.rail === "over" && hub().checkVisibility(), "the list on a phone");
    }
    await wait(() => $$(".hub-group", hub()).length === 5, "a group for each computer");
    check(names() === "This computer,gpu-box,build-node,laptop,studio", "the order: " + names());

    // The state of each in a sign and a word.
    check(state("gpu-box") === "●Connected" && state("build-node") === "●Connected" && state("laptop").startsWith("○Awaysince ") && state("studio") === "!Sign in again", "states: " + ["gpu-box", "build-node", "laptop", "studio"].map(state));
    check(group("laptop").classList.contains("is-away") && $(".hub-row.is-away", group("laptop")), "what is away is grey");

    // What needs the owner stands once, above all computers.
    const asks = $$(".hub-asks .hub-row", hub()).map(one => $(".list-name", one).textContent + " / " + $("small", one).textContent);
    check(words($(".hub-asks .list-day", hub())) === "Needs you1" && asks.join() === "It asks / on gpu-box" && $(".hub-asks .hub-row", hub()).dataset.live === "needs"
      && hub().firstElementChild.matches(".hub-asks") && !rows("gpu-box").includes("It asks"), "what needs the owner: " + asks);

    // Five, in the order of what the owner wrote last. Titles from there stay text.
    check(rows("gpu-box").length === 5 && rows("gpu-box")[1] === "Second" && !rows("gpu-box").includes("Sixth"), "rows: " + rows("gpu-box"));
    check(rows("gpu-box")[0].startsWith("<img") && !$("img[src=x]"), "a title from there is text");
    check($('.hub-row[href="#/there/10/session/s4"]', group("gpu-box"))?.dataset.live === "answering" && rows("build-node").join() === "Run the tests", "an older Eva shows its sessions");
    $('[data-key="more 10"]', hub()).focus();
    $('[data-key="more 10"]', hub()).click();
    check(rows("gpu-box").includes("Long ago") && rows("gpu-box").length === 7, "all of them");
    check(document.activeElement?.dataset.key === "more 10", "More lost focus on hub redraw");
    $('[data-key="more 10"]', hub()).click();
    check(rows("gpu-box").length === 5, "and fewer again");
    check(document.activeElement?.dataset.key === "more 10", "Less lost focus on hub redraw");

    // Another agent is one folded line. So are programs that Eva did not start, without what they were asked.
    const team = $('[data-key="10 agent scout"]', hub());
    check(words(team) === "Scout2" && !$(".hub-inner", group("gpu-box")), "another agent: " + team.textContent);
    team.click();
    check($$(".hub-inner .hub-row", group("gpu-box")).length === 2 && document.activeElement?.dataset.key !== "", "its chats");
    const others = $('[data-key="10 others"]', hub());
    check(words(others) === "4 other programs", "programs: " + others.textContent);
    others.click();
    const lines = $$(".hub-other", group("gpu-box")).map(one => one.textContent);
    check(lines.join() === "Claude Code,OMP · demo-repo,Claude Code · demo-repo,OMP · demo-repo", "their lines: " + lines);
    check(!document.body.innerHTML.includes(secret), "a prompt of another program is on the page");
    // A look at the screen of one, as text and without a way to type.
    const screens = $$("button.hub-other", group("gpu-box"));
    check(screens.length === 1 && !asked.length, "only a screen that can be read opens, and nobody looked yet");
    screens[0].click();
    const seen = await wait(() => $$("dialog[open]").find(one => $(".other-eva-screen", one)), "the screen");
    check($(".other-eva-screen", seen).textContent === "first line\n<b>bold</b>" && !$("input,textarea", seen), "text only");
    check(JSON.stringify(asked) === '[["/gpu-box/look",{"do":"screen_text","id":"o1"}]]', "one look: " + JSON.stringify(asked));
    seen.close();
    check(puts.at(-1).folded.join() === "10 agent scout,10 others", "this Eva keeps what is folded: " + JSON.stringify(puts.at(-1)));

    // Fold, and move with the keys. The focus stays on the head.
    fold("build-node").click();
    check(fold("build-node").getAttribute("aria-expanded") === "false" && !$(".hub-rows", group("build-node")), "folded");
    fold("laptop").focus();
    const press = key => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key, altKey: true, bubbles: true, cancelable: true }));
    press("ArrowUp");
    press("ArrowUp");
    check(names() === "This computer,laptop,gpu-box,build-node,studio" && document.activeElement === fold("laptop"), "moved up: " + names());
    press("ArrowDown");
    check(names() === "This computer,gpu-box,laptop,build-node,studio", "moved down: " + names());
    check($("[aria-live]") && puts.at(-1).order.join() === ",10,12,11,13", "the order is kept: " + JSON.stringify(puts.at(-1)));

    // Take a group by its head. Letting go does not fold it, and Escape puts it back.
    if (!phone) {
      const mouse = (type, y, on = window) => on.dispatchEvent(new PointerEvent(type, { clientX: 5, clientY: y, button: 0, pointerType: "mouse", bubbles: true, cancelable: true }));
      const middle = node => { const { top, height } = node.getBoundingClientRect(); return top + height / 2; };
      const drag = (from, to) => { mouse("pointerdown", middle(fold(from)), fold(from)); mouse("pointermove", to); check($(".hub-group.is-dragged") === group(from), "what is dragged"); };
      drag("studio", group("This computer").getBoundingClientRect().top + 1);
      mouse("keydown", 0, window);
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      check(names().endsWith("studio") && !$(".is-dragged"), "Escape puts it back");
      drag("studio", group("This computer").getBoundingClientRect().top + 1);
      mouse("pointerup", 0);
      check(names().startsWith("studio,This computer") && fold("studio").getAttribute("aria-expanded") === "true", "dragged to the top: " + names());
      await new Promise(resolve => setTimeout(resolve, 20)); // Until then a click belongs to the drag.
    }

    // The menu has the same and more.
    const menu = (name, entry) => {
      $('[aria-label="Options for ' + name + '"]', group(name)).click();
      const items = $$(".menu-item");
      if (entry) items.find(one => one.textContent.trim() === entry).click();
      return items.map(one => one.textContent.trim());
    };
    const first = names().split(",")[0];
    const offers = menu("gpu-box", "Move down");
    for (const one of ["New chat", "Find an earlier session…", "Copy an agent from there…", "Ask it again now", "Connection and nicknames", "Move up", "Leave out of this list"]) check(offers.includes(one), "the menu lacks " + one + ": " + offers);
    check(names().indexOf("laptop") < names().indexOf("gpu-box") && names().split(",")[0] === first, "moved by the menu: " + names());
    check(document.activeElement?.dataset.key === "hub-menu 10", "hub head menu lost focus: " + document.activeElement?.outerHTML);

    // News come by themselves, also to a list that somebody uses.
    news(() => { all = [{ ...box, chats: { needs_you: 0, rows: [{ ...box.chats.rows[1], updated: ago(-1000), title: "Second" }] } }, old, { ...gone, problem: null }, locked]; });
    await wait(() => !$(".hub-asks", hub()) && state("laptop") === "●Connected", "the news");
    check($(".hub-row", group("gpu-box")).dataset.live === "new", "a new answer has a mark");

    // A press on a chat of a computer that is away tries that computer again.
    news(() => { all = [box, old, gone, locked]; });
    await wait(() => group("laptop").classList.contains("is-away"), "away again");
    const before = asked.length;
    $(".hub-row", group("laptop")).click();
    await wait(() => asked.length > before && asked[before][0] === "/laptop", "a new try");
    check(location.hash === "#/there/12/chat/l1/eva", "its chat opens: " + location.hash);
    check(document.documentElement.scrollWidth <= innerWidth + 1, "wider than the screen");
    check(!/\bnull\b|undefined|NaN/.test(hub().textContent), "a gap in the words");
    return "ok";
  } catch (error) {
    return String(error.stack || error);
  } finally {
    window.fetch = original;
  }
})()
