// Made-up Evas on two other computers. No SSH and no other computer is used.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const button = (text, root = document) => [...root.querySelectorAll("button")].find(b => b.textContent.trim() === text);
  const top = () => [...document.querySelectorAll("dialog[open]")].pop();
  const card = name => [...document.querySelectorAll(".machine-card")].find(c => $("h2", c).textContent === name);
  const fit = why => check(document.documentElement.scrollWidth <= innerWidth + 1, why + " is wider than the screen");
  const base = "/api/local/other-evas";
  const overview = {
    format: "eva-overview-1", version: "0.24.1", web_address: "https://eva.example.com", made_at: "2026-12-04T06:00:00Z", needs_you: 2,
    agents: [{ id: "agent-reviewer", name: "<img src=x onerror=alert(1)>", engine: "Codex", model: "", last_used: null }],
    routines: [{ id: "r1", name: "Nightly check", schedule: "Every day at 02:00", on: true, next_run: null, last_result: "failed" }],
    sessions: [{ id: "ws_1", agent: "Reviewer", project: "demo-repo", state: "needs_you", title: "Which color?" }],
    left_out: { agents: 3, routines: 0, sessions: 0 } };
  let eva = { name: "gpu-box", id: "demo@192.0.2.10", mention: "a1", nicknames: ["attic"], address: "demo@192.0.2.10", system: null, chats: null, answered_at: "2026-12-04T06:00:00Z", problem: null, chat_command: "ssh -t gpu-box 'exec eva chat'", overview };
  const slow = { ...eva, name: "build-node", id: "demo@192.0.2.11", mention: "a2", nicknames: [], chat_command: null, problem: { code: "not_reachable", text: "build-node did not answer." },
    overview: { ...overview, web_address: "javascript:alert(1)", needs_you: 0, sessions: [] } };
  const plan = { place: "gpu-box", nothing_to_do: false, stamp: "reviewed", todo: ["Choose a model for it on gpu-box."],
    agent: { name: "Eva", change: "changed", parts: ["instructions"],
      new: { name: "Eva", role: "Helper", instructions: "New <b>words</b>.", style: "balanced", avatar: "owl", color: "#4a6ee0" },
      now: { name: "Eva", role: "Helper", instructions: "Old words.", style: "balanced", avatar: "owl", color: "#4a6ee0" } },
    skills: [{ name: "check-style", change: "changed", why: null, used_by: ["Second"], files: { "SKILL.md": "Skill words." } }],
    routines: [{ name: "Old date", change: "skipped", why: "Its date has passed.", switches_off: false, now: null, new: { when: "Once on 2020-01-02", prompt: "Say hello." } }] };
  const calls = [], original = window.fetch;
  let holdAct = false, moved = true, shownThere = [eva, slow], answerLate = null, failCopy = null;
  let version = 1, hears = [], leftOut = [], broken = false;
  const news = () => { version++; hears.splice(0).forEach(go => go()); };
  window.fetch = async (input, opts = {}) => {
    const { pathname, origin } = new URL(input, location.href);
    if (origin !== location.origin) throw new Error("external request");
    if (pathname === "/api/today") {
      if (broken) return new Response("", { status: 500 });
      return Response.json({ pending: 0, needs_you: [], question_threads: [], sessions: [], runs: [], custom_routines_enabled: false });
    }
    if (!pathname.startsWith(base)) return original(input, opts);
    // A computer is named by its id where it is known.
    const path = decodeURIComponent(pathname.slice(base.length)).replace("id:demo@192.0.2.10", "gpu-box").replace("id:demo@192.0.2.11", "build-node");
    const method = opts.method || "GET", body = opts.body ? JSON.parse(opts.body) : null;
    calls.push([method, path, body]);
    if (method === "GET") {
      if (Number(new URL(input, location.href).searchParams.get("seen")) === version) await new Promise((go, stop) => {
        hears.push(go);
        opts.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError")));
      });
      return Response.json({ computers: shownThere, left_out: leftOut, groups: { order: [], folded: [] }, version, ask_again_seconds: 180 });
    }
    if (path.endsWith("/names")) { eva = { ...eva, nicknames: ["attic", "big one"] }; news(); return Response.json({ nicknames: eva.nicknames }); }
    if (path.endsWith("/build-node")) return new Promise(resolve => { answerLate = () => resolve(Response.json(slow)); });
    if (path.endsWith("/build-node/act")) {
      const after = structuredClone(slow);
      after.overview.routines[0].on = false;
      return Response.json(after);
    }
    if (path.endsWith("/act")) {
      if (holdAct) await new Promise(resolve => { holdAct = resolve; });
      eva = structuredClone(eva);
      if (body.do === "session_stop") eva.overview.sessions = [];
      if (body.do.startsWith("routine_o")) eva.overview.routines[0].on = body.do === "routine_on";
    }
    if (path.endsWith("/copy")) {
      if (!body.stamp) return Response.json(plan);
      if (failCopy === "next") return new Promise(resolve => {
        failCopy = () => resolve(Response.json({ error: "gpu-box did not answer.", code: "not_reachable" }, { status: 502 }));
      });
      if (moved) { moved = false; return Response.json({ error: "Something changed since you looked. Review the copy again.", code: "changed" }, { status: 409 }); }
      return Response.json({ complete: true, text: "Eva is up to date on gpu-box.", todo: plan.todo });
    }
    return Response.json(eva);
  };
  const sent = path => calls.filter(c => c[1] === path);
  try {
    // Computers has one calm line for each: its Eva, and at most two buttons and the menu. What runs
    // there is in the side bar and on the page Routines. Opening a page changes and asks nothing.
    // Every page listens, so this one may be waiting for news of the list from before.
    (await import("/ui/other-evas.js")).forgetEva("");
    location.hash = "#/machines";
    await wait(() => card("gpu-box")?.textContent.includes("Eva there: 0.24.1"), "the known Eva");
    const box = card("gpu-box");
    check(box.textContent.includes("also attic") && button("Open its Eva", box), "its nickname, and the way to its Eva: " + box.textContent);
    check([...box.querySelectorAll("button, a")].filter(b => b.checkVisibility()).length <= 3, "a card with too many buttons");
    check(!box.textContent.includes("Nightly check") && !box.textContent.includes("Reviewer"), "what works there stands somewhere else now");
    check(card("build-node").textContent.includes("build-node did not answer. This is what it said before."), "the reason");
    check(calls.every(c => c[0] === "GET" && c[1] === ""), "opening a page only reads the list: " + JSON.stringify(calls));
    fit("Computers");

    // Its name and nicknames.
    $('[aria-label="More for gpu-box"]', box).click();
    [...document.querySelectorAll(".menu-item")].find(b => b.textContent.trim() === "Name and nicknames").click();
    const field = [...top().querySelectorAll("input")][1];
    check(field.value === "attic", "the nicknames there are");
    field.value = "attic, big one";
    button("Save", top()).click();
    await wait(() => !top(), "the names are saved");
    check(JSON.stringify(sent("/gpu-box/names").at(-1)[2]) === '{"nicknames":["attic"," big one"]}', "what is saved: " + JSON.stringify(sent("/gpu-box/names")));

    // Routines: those of every computer under its name.
    location.hash = "#/routines";
    const routines = name => [...document.querySelectorAll(".other-eva-routines .other-eva-line")][name === "gpu-box" ? 0 : 1];
    await wait(() => routines("build-node"), "the routines of both");
    check(routines("gpu-box").textContent.includes("Nightly check") && routines("gpu-box").textContent.includes("last run failed"), "a routine there");
    // How long ago it answered goes on in its place.
    const { renewAgingText } = await import("/ui/dom.js");
    const answered = [...document.querySelectorAll(".other-eva-routines *")].find(n => !n.children.length && n.textContent.startsWith("Answered "));
    const clock = Date.now;
    Date.now = () => Date.parse("2026-12-04T06:01:00Z");
    renewAgingText();
    check(answered?.isConnected && answered.textContent === "Answered 1 min ago", "the age stands still: " + answered?.textContent);
    Date.now = clock;
    fit("Routines");
    // A choice goes before a question whose answer comes late, and that answer does not undo it.
    const { ask } = await import("/ui/other-evas.js");
    void ask("build-node");
    await wait(() => answerLate, "build-node is asked");
    button("Turn off", routines("build-node")).click();
    await wait(() => button("Turn on", routines("build-node")), "a choice while the computer is being asked");
    check(sent("/build-node/act").length === 1, "the choice is sent once");
    answerLate();
    await new Promise(resolve => setTimeout(resolve, 50));
    check(button("Turn on", routines("build-node")), "an earlier answer that comes late");
    button("Turn off", routines("gpu-box")).focus();
    button("Turn off", routines("gpu-box")).click();
    await wait(() => button("Turn on", routines("gpu-box")), "the routine is off");
    check(JSON.stringify(sent("/gpu-box/act")[0][2]) === '{"do":"routine_off","id":"r1"}', "one fixed action with an id");
    check(document.activeElement?.textContent === "Turn on", "the focus was lost");
    // While one is carried out the others show that they wait.
    holdAct = true;
    button("Turn on", routines("gpu-box")).click();
    await wait(() => typeof holdAct === "function", "a choice under way");
    check(button("Run now", routines("gpu-box")).getAttribute("aria-disabled") === "true", "a second choice is not on offer");
    button("Run now", routines("gpu-box")).click();
    holdAct();
    holdAct = false;
    await wait(() => button("Turn off", routines("gpu-box")), "the choice is done");
    check(sent("/gpu-box/act").length === 2 && !button("Run now", routines("gpu-box")).hasAttribute("aria-disabled"), "one choice at a time");

    // Agents: a copy goes from the menu of an agent to a computer, and shows everything before one yes.
    const { copyTo, agentsThere } = await import("/ui/other-evas.js");
    const before = calls.length;
    location.hash = "#/agents";
    await wait(() => $(".view.agents, .agent-library, [data-view=agents]") || $("h1")?.textContent.includes("Agents"), "the page Agents");
    check(calls.length === before && !document.body.textContent.includes("alert(1)"), "another page asks nothing");
    agentsThere(eva);
    check(top().textContent.includes("<img src=x") && !$("img[src=x]", top()), "a name from another computer stays text");
    top().close();
    const again = async () => {
      copyTo({ id: "eva", name: "Eva" });
      const line = [...top().querySelectorAll(".other-eva-line")].find(l => l.textContent.includes("gpu-box"));
      button("Compare", line).click();
      await wait(() => button("Copy to gpu-box", top()), "the review");
    };
    await again();
    const shown = top().textContent;
    for (const part of ["New <b>words</b>.", "Old words.", "Skill words.", "also applies to: Second", "Its date has passed.", "Not copied", "Choose a model"]) {
      check(shown.includes(part), "the review lacks " + part);
    }
    check([...top().querySelectorAll("details")].map(d => d.open).join() === "true,true,false", "what changes is open, what stays is folded");
    check(!$("b", top()) && sent("/gpu-box/copy").length === 1, "a review only");
    check(top().scrollWidth <= innerWidth + 1, "the review is wider than the screen");
    button("Copy to gpu-box", top()).click();
    await wait(() => button("Compare again", top()), "a change in between is refused");
    button("Compare again", top()).click();
    await wait(() => button("Copy to gpu-box", top()), "the new review");
    button("Copy to gpu-box", top()).click();
    await wait(() => top()?.textContent.includes("Eva is up to date on gpu-box."), "the result");
    const copies = sent("/gpu-box/copy").map(c => c[2]);
    check(copies.length === 4 && copies[3].stamp === "reviewed" && copies[3].from === "here" && copies[3].agent === "eva", "exactly what was reviewed");
    button("Close", top().querySelector("footer")).click();

    // A copy that fails after its window was closed says so.
    await again();
    failCopy = "next";
    button("Copy to gpu-box", top()).click();
    await wait(() => typeof failCopy === "function", "the copy under way");
    top().close();
    failCopy();
    await wait(() => $("#studio-flash")?.textContent.includes("gpu-box did not answer."), "the failure after closing");

    // Today has a line for each chat that waits, and a press opens it.
    location.hash = "#/today";
    await wait(() => $('[data-item^="eva-"]'), "the lines on Today");
    const lines = [...document.querySelectorAll('[data-item^="eva-"]')];
    check(lines.length === 1 && lines[0].textContent.includes("Which color?") && lines[0].textContent.includes("Needs you on gpu-box"), "only what waits: " + lines.map(l => l.textContent));
    check(lines[0].outerHTML.includes("#/there/demo%40192.0.2.10/session/ws_1"), "it leads to the question");
    await wait(() => $(".td-now").textContent, "the sentence about now");
    check($(".td-now").textContent === "Nothing here needs you.", "not a quiet day: " + $(".td-now").textContent);
    fit("Today");

    // Without an answer from this Eva it is not said that there are no requests, right above one.
    broken = true;
    location.hash = "#/agents";
    await wait(() => !$(".td-now"), "another page");
    location.hash = "#/today";
    await wait(() => $('[data-item^="eva-"]') && document.body.innerText.includes("Try Refresh"), "Today without its own list: ");
    check(!document.body.innerText.includes("No requests"), "a request stands under words that say there is none");
    broken = false;

    // One that was left out of the side bar has a way back on its card.
    const { stopShowing } = await import("/ui/other-evas.js");
    shownThere = [slow];
    leftOut = ["user@192.0.2.10"]; // As the card has it.
    void stopShowing("gpu-box");
    await wait(() => $("#studio-flash")?.textContent.includes("Computers has a button that brings it back."), "what was done");
    location.hash = "#/machines";
    news();
    await wait(() => card("gpu-box") && button("Show in the side bar again", card("gpu-box")), "the way back");
    button("Show in the side bar again", card("gpu-box")).click();
    await wait(() => sent("/gpu-box").at(-1)?.[0] === "POST", "it is asked");
    leftOut = [];
    shownThere = [eva, slow];
    news();
    await wait(() => !button("Show in the side bar again", card("gpu-box")), "it is back");

    // A computer that is no longer saved goes away with the next news.
    location.hash = "#/routines";
    await wait(() => document.body.textContent.includes("build-node"), "both are there");
    shownThere = [eva];
    news();
    await wait(() => !document.body.textContent.includes("build-node"), "the computer that is gone");
    return "ok";
  } catch (error) {
    return String(error.stack || error);
  } finally {
    window.fetch = original;
  }
})()
