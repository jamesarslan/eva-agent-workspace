// The companion must tell the truth, keep saved choices and stay off every control.
(async () => {
  const q = s => document.querySelector(s);
  const check = (ok, what) => { if (!ok) throw Error(what); };
  const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
  const wait = async (probe, hint) => {
    const until = performance.now() + 7000;
    while (!probe()) {
      if (performance.now() > until) throw Error("Waiting for " + hint);
      await pause(16);
    }
    return probe();
  };
  const key = "eva.studio.pet", saved = () => JSON.parse(localStorage.getItem(key));
  const mood = () => q(".pet .pet-sprite").dataset.pose;
  const bubbles = () => [...document.querySelectorAll(".pet-says")].filter(n => n.checkVisibility());
  const press = text => [...q(".pet-menu").querySelectorAll("button")].find(b => b.textContent.trim() === text).click();
  const tick = text => [...q(".pet-menu").querySelectorAll("label")].find(l => l.textContent.startsWith(text)).querySelector("input").click();
  const openMenu = async () => { q(".pet-more").click(); await wait(() => q(".pet-menu[data-side] label"), "companion options"); };
  const original = window.fetch;
  let quietList = false;
  window.fetch = (url, options = {}) => {
    const u = new URL(url, location.href);
    if (u.pathname === "/api/today") {
      return Promise.resolve(Response.json({ pending: 0, needs_you: [], sessions: null, runs: null, routine_runs: null }));
    }
    if (quietList && u.pathname === "/api/local/other-evas") {
      if (u.searchParams.get("mine") === "quiet") {
        return new Promise((_, stop) => options.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError"))));
      }
      return Promise.resolve(Response.json({ version: 1, computers: [], ask_again_seconds: 180,
        here: { mark: "quiet", rows: [], more: 0, asks: [], archived: false, used: {} } }));
    }
    return original(url, options);
  };
  const pet = await import("/ui/pet.js");
  await wait(() => q(".pet .pet-sprite"), "companion");
  pet.waiting("chat", 0);
  pet.waiting("work", 0);
  const covered = () => {
    const root = q(".pet"), box = root.getBoundingClientRect();
    if (root.dataset.place !== "float") return "";
    for (let y = 1; y < 8; y++) for (let x = 1; x < 8; x++) {
      const hit = document.elementsFromPoint(box.left + box.width * x / 8, box.top + box.height * y / 8).find(n => !root.contains(n));
      const use = hit?.closest("a,button,input,textarea,select,.chat-composer,.approval-card,.work-approval-card,.work-question-card");
      if (use) return use.id || use.className || use.tagName;
    }
    return "";
  };
  // Pictures it stands on.
  const pictured = () => {
    const root = q(".pet"), box = root.getBoundingClientRect();
    if (root.dataset.place !== "float" || "away" in root.dataset) return "";
    return [...document.querySelectorAll("#main-content :is(svg,img)")].filter(n => {
      const r = n.getBoundingClientRect();
      return n.checkVisibility() && r.left < box.right - 2 && r.right > box.left + 2 && r.top < box.bottom - 2 && r.bottom > box.top + 2;
    }).map(n => n.closest("[class]").className.baseVal ?? n.className).join(", ");
  };
  // Words it stands on.
  const worded = () => {
    const root = q(".pet"), box = root.getBoundingClientRect();
    if (root.dataset.place !== "float" || "away" in root.dataset) return "";
    const walk = document.createTreeWalker(q("#main-content"), NodeFilter.SHOW_TEXT);
    while (walk.nextNode()) {
      const { currentNode: text } = walk, range = document.createRange();
      if (!text.data.trim() || !text.parentElement.checkVisibility()) continue;
      range.selectNodeContents(text);
      if ([...range.getClientRects()].some(r => r.left < box.right - 8 && r.right > box.left + 24 && r.top < box.bottom - 2 && r.bottom > box.top + 2)) return text.data.trim();
    }
    return "";
  };
  const tab = hidden => {
    if (hidden) Object.defineProperty(document, "hidden", { value: true, configurable: true });
    else delete document.hidden;
    document.dispatchEvent(new Event("visibilitychange"));
  };

  // Home makes its own room: the side bar, or the top bar on a phone.
  check(q(".pet").closest(innerWidth <= 860 ? "#header" : ".rail-foot"), "companion has no home");
  check(document.documentElement.scrollWidth <= innerWidth + 1, "companion makes the page wider");
  check(q("#refresh-btn").getBoundingClientRect().right <= innerWidth + 1, "companion pushes a control off the screen");

  // While the list or the phone's badge already names waiting things, the raised paw is enough.
  await wait(() => q("#one-list .list-asks") || !q("#chat-threads-badge").hidden, "list waiting mark");
  pet.waiting("chat", 2);
  await wait(() => mood() === "wait", "raised paw");
  check(!bubbles().length, "a bubble while the list already names what waits");
  pet.waiting("chat", 0);

  // Without a waiting mark in view, it speaks once and never repeats an unchanged count.
  quietList = true;
  (await import("/ui/other-evas.js")).forgetMine();
  await wait(() => !q("#one-list .list-asks") && q("#chat-threads-badge").hidden, "quiet list");
  pet.waiting("chat", 2);
  await wait(() => mood() === "wait", "raised paw");
  if (innerWidth > 1030) {
    check(bubbles().length === 1 && q(".pet-line").textContent === "2 things need your OK", "wrong request count");
    check(q(".pet-line").getAttribute("href") === "#/chat?focus=approvals", "wrong request link");
    q(".pet-hush").click();
    pet.waiting("chat", 2);
    check(!bubbles().length, "repeated an unchanged count");
    pet.waiting("work", 1);
    check(bubbles().length === 1 && q(".pet-line").textContent === "3 things are waiting for you", "Work requests are not approvals");
  }
  // On any width the line is also in the options, where nothing has to be covered.
  await openMenu();
  check(q(".pet-menu-line").textContent.includes(innerWidth > 1030 ? "3 things" : "2 things"), "request missing from the options");
  q(".pet-menu").hidePopover();
  pet.waiting("chat", 0);
  pet.waiting("work", 0);
  check(!bubbles().length && mood() !== "wait", "request stayed after it was answered");

  // A stopped reply is not a success, and only a job that was seen running can finish.
  pet.activity("think"); check(mood() === "think", "not thinking");
  pet.activity("type"); check(mood() === "type", "not typing");
  pet.activity(""); check(!["done", "worry"].includes(mood()), "celebrated a stop");
  pet.activity("done"); check(mood() === "done", "missed a finished reply");
  // Chat is not open here, so a finished reply is news.
  if (innerWidth > 1030) check(bubbles().length === 1 && q(".pet-line").textContent === "Your answer is ready", "a reply finished elsewhere without a word");
  q(".pet-hush")?.click();
  await wait(() => mood() === "idle", "calm after a reply");
  const old = { id: "run-rt-101", name: "Morning briefing", outcome: "done" }; // Already there when the page opened.
  pet.workNews({ runs: [{ id: "old", state: "done" }], routine_runs: [old], sessions: [] });
  check(mood() === "idle" && !bubbles().length, "announced old work");
  pet.workNews({ runs: [{ id: "old", state: "done" }], routine_runs: [{ id: "b", name: "Daily brief", outcome: "done" }, old], sessions: [] });
  check(mood() === "done", "missed a finished routine");
  if (innerWidth > 1030) check(bubbles().length === 1 && q(".pet-line").textContent === "“Daily brief” finished, not checked", "wrong routine line");
  // A list that could not be read, or an older run that moves up after a delete, is not news.
  await wait(() => mood() === "idle", "calm after a routine");
  q(".pet-hush")?.click();
  pet.workNews({ runs: null, sessions: null, routine_runs: null });
  pet.workNews({ runs: [], sessions: [], routine_runs: [old, { id: "z", name: "Older brief", outcome: "done" }] });
  check(mood() === "idle" && !bubbles().length, "announced an older routine run");
  // A run or a Work turn is news once it has been seen unfinished. A Work turn can end badly, so it gets no cheer.
  const news = (before, after, text, href, face) => {
    pet.workNews({ runs: [], sessions: [], routine_runs: null, ...before });
    check(!bubbles().length, "announced unfinished work");
    pet.workNews({ runs: [], sessions: [], routine_runs: null, ...after });
    check(mood() === face, text + ": " + mood());
    if (innerWidth > 1030) check(q(".pet-line").textContent === text && q(".pet-line").getAttribute("href") === href, "wrong news for " + text);
    q(".pet-hush")?.click();
  };
  news({ sessions: [{ id: "s1", status: "running", project_name: "demo-repo" }] }, { sessions: [{ id: "s1", status: "idle", project_name: "demo-repo" }] },
    "The turn in demo-repo has ended", "#/work/s/s1", "idle");
  news({ runs: [{ id: "r1", state: "running" }] }, { runs: [{ id: "r1", state: "done" }] }, "A run finished", "#/runs/r1", "done");
  news({ runs: [{ id: "r1", state: "waiting" }] }, { runs: [{ id: "r1", state: "failed" }] }, "A run needs a look", "#/runs/r1", "worry");

  // Dismissed news is over. It does not come back with the tab or with a pat.
  if (innerWidth > 1030) {
    pet.activity("done");
    q(".pet-hush").click();
    tab(true);
    tab(false);
    check(!bubbles().length, "dismissed news came back with the tab");
    q(".pet-home").click();
    check(!bubbles().length, "dismissed news came back with a pat");
    // What arrives while the tab is hidden is said once, when the person is back.
    tab(true);
    pet.activity("done");
    check(!bubbles().length, "spoke in a hidden tab");
    tab(false);
    check(bubbles().length === 1 && q(".pet-line").textContent === "Your answer is ready", "kept quiet about news from a hidden tab");
    q(".pet-hush").click();
    tab(true);
    tab(false);
    check(!bubbles().length, "said the same news twice");
    // A dismissed request does not come back with the tab either, but the options still have it.
    pet.waiting("chat", 1);
    q(".pet-hush").click();
    tab(true);
    tab(false);
    check(!bubbles().length, "a dismissed request came back with the tab");
    await wait(() => mood() === "wait", "the raised paw after a dismissed request");
    await openMenu();
    check(q(".pet-menu-line")?.textContent === "1 thing needs your OK", "a dismissed request left the options");
    q(".pet-menu").hidePopover();
    pet.waiting("chat", 0);
  }
  // News is also over once its page is open.
  pet.workNews({ runs: null, sessions: null, routine_runs: [old] });
  pet.workNews({ runs: null, sessions: null, routine_runs: [{ id: "c", name: "Daily brief", outcome: "done" }, old] });
  location.hash = "#/routines";
  await pause(100);
  await openMenu();
  check(!q(".pet-menu-line"), "news stayed after its page was opened");
  q(".pet-menu").hidePopover();
  location.hash = "#/settings";
  await wait(() => q(".pet-setting"), "Settings");

  // A pat answers differently each time.
  const answers = [];
  for (let i = 0; i < 4; i++) { q(".pet-home").click(); answers.push(mood()); }
  check(new Set(answers).size === 4, "every pat looks the same: " + answers);

  // Nothing moves in a hidden tab.
  tab(true);
  check(!q(".pet").getAnimations({ subtree: true }).some(a => a.playState === "running"), "moves in a hidden tab");
  tab(false);

  // In a corner it stays off the message box and every button, or goes home.
  await openMenu();
  press("Move to a corner");
  check(saved().place === "float" && saved().corner === "br", "did not move to a corner");
  for (const hash of ["#/", "#/today", "#/settings", "#/models", "#/routines"]) {
    location.hash = hash;
    await pause(1200);
    check(!covered(), hash + ": companion covers " + covered());
    await wait(() => !pictured() && !worded(), hash + ": a place without words, not on " + (pictured() || worded()));
    check(document.documentElement.scrollWidth <= innerWidth + 1, hash + " overflows");
  }

  // A Work approval or question is a request too. The raised paw is enough beside it.
  location.hash = "#/work/s/ws_demo1";
  const card = await wait(() => q(".work-approval-card,.work-question-card"), "a waiting Work request");
  let hops = 0;
  for (const corner of ["br", "bl", "tr"]) {
    q(".pet-home").dispatchEvent(new KeyboardEvent("keydown", { key: corner[0] === "b" ? "ArrowDown" : "ArrowUp" }));
    q(".pet-home").dispatchEvent(new KeyboardEvent("keydown", { key: corner[1] === "l" ? "ArrowLeft" : "ArrowRight" }));
    if (q(".pet").getAnimations().some(a => a.playState === "running")) {
      hops++;
      check(getComputedStyle(q(".pet-home")).pointerEvents === "none", "takes clicks while it hops");
    }
    card.scrollIntoView({ block: "center" });
    await pause(1200);
    await wait(() => getComputedStyle(q(".pet-home")).pointerEvents !== "none" || q(".pet").dataset.away, "cannot be clicked in " + corner);
    check(!covered(), "Work request, " + corner + ": companion covers " + covered());
  }
  check(hops || innerWidth < 720 || matchMedia("(prefers-reduced-motion: reduce)").matches, "never hopped");
  pet.waiting("work", 0);
  pet.waiting("work", 5);
  check(mood() === "wait" && !bubbles().length, "a bubble beside the request itself");
  pet.waiting("work", 0);

  // Top right on Today are the small step icons of a factory card.
  location.hash = "#/today";
  await pause(1500);
  check(saved().corner === "tr" && !covered(), "Today: companion covers " + covered());
  await wait(() => !pictured() && !worded(), "a place on Today, not on " + (pictured() || worded()));

  // The options are on the companion itself.
  await openMenu();
  tick("Less movement");
  check(saved().still === true && q(".pet").dataset.still === "true", "Less movement was not saved");
  tick("Quiet hours");
  check(saved().quiet === true, "Quiet hours were not saved");
  press("Hide");
  check(saved().place === "off" && !q(".pet").checkVisibility(), "Hide did not hide it");
  location.hash = "#/settings";
  await wait(() => q(".pet-setting button"), "companion in Settings");
  window.fetch = original;
  return "ok";
})()
