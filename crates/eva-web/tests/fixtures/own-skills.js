// What Eva learned: the line under an answer and in a Work session, and the Skills page.
// The routes for her own skills are made up here. Everything else is the real page.
(async () => {
  const original = window.fetch;
  const $ = s => document.querySelector(s);
  const check = (ok, why) => { if (!ok) throw new Error(innerWidth + "px: " + why); };
  const wait = async (probe, why, ms = 5500) => {
    const end = performance.now() + ms;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    return probe();
  };
  const skill = body => ({ "SKILL.md": "---\nname: contact-sheet\ndescription: Make a contact sheet.\n---\n" + body + "\n" });
  const now = Math.floor(Date.now() / 1000);
  const change = (id, over) => ({ id, agent: "eva", name: "contact-sheet", what: "changed", by: "work", place: "chat", thread: "", state: "done",
    reason: "", line: "Learned: contact-sheet", about: "Time under each picture.", created: now, is_new: false,
    before: skill("Put the time on it."), after: skill("Put the time under it."), ...over });
  const changes = {
    a: change("a"), late: change("late", { by: "look_back", about: "Name the font." }), w: change("w", { place: "work" }),
    d: change("d", { name: "clean-up", what: "created", by: "look_back", state: "waiting", is_new: true, before: null, line: "Skill to check: clean-up",
      about: "Tidy a folder.", reason: "Its steps delete a whole project or something outside it." }),
  };
  let own = { name: "contact-sheet", description: "Make a contact sheet.", files: ["SKILL.md"], locked: false, state: "in_use", idle: 0, wanted: false,
    used: 4, last_used: null }, mode = "on", refuse = "";
  const under = ["a"], posts = [];
  const answer = { id: 2, dot_id: "eva", sender: "assistant", turn_id: "one", content: "The sheet is ready.",
    created_at: new Date().toISOString(), notices: [{ kind: "skill_learned", text: "Learned: contact-sheet" }] };
  const rows = [{ id: 1, dot_id: "eva", sender: "user", turn_id: "one", turn_outcome: "done", content: "Always put the time under it." }, answer];
  const post = input => {
    posts.push(input.op);
    if (refuse) return Response.json({ error: refuse, code: "own_skills" }, { status: 409 });
    const c = changes[input.id];
    if (input.op === "undo") { c.state = "undone"; return Response.json({ change: c }); }
    if (input.op === "accept") { c.state = "done"; return Response.json({ change: c }); }
    if (input.op === "discard") c.state = "discarded";
    if (input.op === "mode") mode = input.mode;
    if (input.op === "lock" || input.op === "unlock") own.locked = input.op === "lock";
    if (input.op === "put_away" || input.op === "bring_back") own.state = input.op === "put_away" ? "put_away" : "in_use";
    return Response.json({ ok: true });
  };
  window.fetch = async (url, opts = {}) => {
    const at = new URL(url, location.href), ask = at.searchParams;
    if (at.pathname === "/api/own-skills") {
      if (opts.method === "POST") return post(JSON.parse(opts.body));
      if (ask.has("message")) return Response.json({ changes: ask.get("message") === "2" ? under.map(id => changes[id]) : [] });
      if (ask.has("change")) return Response.json({ change: changes[ask.get("change")] });
      const known = Object.values(changes);
      if (ask.has("skill")) return Response.json({ skill: { ...own, texts: skill("Put the time under it.") }, changes: known.filter(c => c.name === own.name) });
      return Response.json({ mode, mark_after: 30, away_after: 60, drafts: known.filter(c => c.state === "waiting"),
        agents: [{ id: "eva", name: "Eva", off: false, skills: [{ ...own, last: known.find(c => c.state === "done" && c.name === own.name) || null }] }] });
    }
    if (at.pathname === "/api/dots/eva/messages" && ask.get("thread_id") === "th-main")
      return Response.json({ dot_id: "eva", thread_id: "th-main", messages: rows.map(m => ({ ...m })) });
    const reply = await original.call(window, url, opts);
    if (!/^\/api\/local\/work-sessions\/ws_[^/]+$/.test(at.pathname)) return reply;
    const detail = await reply.json(), seq = Math.max(0, ...detail.events.map(e => e.seq)) + 1;
    detail.events.push({ seq, at: answer.created_at, kind: "status", payload: { state: "learned", text: "Learned: contact-sheet", change: "w" } });
    // The proposed text only comes with a request of its own, never with the events.
    const question = { request_id: "theirs", tool_name: "manage_skill", summary: "Change release-check in your skill library", ...(ask.has("after") ? { detail: "Replace\none thread\n\nWith\ntwo threads" } : { partial: true }) };
    detail.session.native_tools = true;
    return Response.json({ ...detail, pending_approvals: [question], events_last_seq: seq });
  };
  const lines = () => [...document.querySelectorAll(".learned-line")];
  const button = (root, text) => [...root.querySelectorAll("button")].find(b => b.textContent === text && !b.disabled);
  const press = async (root, text) => (await wait(() => root() && button(root(), text), "missing button " + text)).click();
  const top = () => [...document.querySelectorAll("dialog.studio-sheet")].at(-1);
  try {
    // Chat: the line, its difference, Undo, and the same state after coming back.
    location.hash = "#/";
    await wait(() => lines().length === 1 && button(lines()[0], "Undo"), "no line under the answer");
    await press(() => lines()[0], "See");
    await wait(() => top()?.querySelector(".added")?.innerText.includes("under it") && top().querySelector(".removed").innerText.includes("on it"), "the difference is missing");
    check(top().innerText.includes("Written by Eva") && top().scrollWidth <= top().clientWidth + 1, "the panel of a change");
    await press(top, "Close");
    refuse = "The skill was changed since.";
    await press(() => lines()[0], "Undo");
    await wait(() => lines()[0].innerText.includes(refuse) && button(lines()[0], "Undo"), "a refused undo says nothing");
    refuse = "";
    await press(() => lines()[0], "Undo");
    await wait(() => lines()[0].innerText === "Learned: contact-sheet. Undone.", "Undo did not finish");

    // A session of Work shows the same line, with Undo.
    const { sessions } = await (await original.call(window, "/api/local/work-sessions")).json();
    location.hash = "#/work/s/" + sessions[0].id;
    await wait(() => $(".work-milestone .learned-line") && button($(".work-milestone"), "Undo") || lines().some(l => button(l, "Undo")), "no line in the session");
    check(document.querySelectorAll('[data-note="learned"]').length === 1, "one quiet line in the session");
    await press(() => $('[data-note="learned"]'), "Undo");
    await wait(() => $('[data-note="learned"]').innerText.endsWith("Undone."), "Undo in Work did not finish");
    check(changes.w.state === "undone", "the wrong change was undone");
    await wait(() => $(".work-approval-card pre")?.innerText.includes("two threads"), "the question about a person's skill does not show the change");

    // The Skills page: a draft with its reason, and what a person can do with a skill.
    location.hash = "#/market";
    const section = () => $(".own-skills"), row = name => [...section().querySelectorAll(".market-usage-row")].find(r => r.querySelector("strong").textContent === name);
    await wait(() => section() && row("clean-up"), "the draft is missing");
    check(row("clean-up").innerText.includes("Its steps delete a whole project"), "the reason is missing");
    check(row("contact-sheet").innerText.includes("Used 4 times in 90 days"), "the use is missing");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "the page is too wide");
    await press(() => row("clean-up"), "See");
    await wait(() => top()?.innerText.includes("Waits for you"), "the draft did not open");
    await press(top, "Save skill");
    await wait(() => changes.d.state === "done" && !row("clean-up"), "the draft was not saved");
    await press(() => row("contact-sheet"), "Lock");
    await wait(() => row("contact-sheet")?.innerText.includes("Locked") && own.locked, "Lock");
    await press(() => row("contact-sheet"), "Unlock");
    await wait(() => row("contact-sheet") && button(row("contact-sheet"), "Lock"), "Unlock");
    await press(() => row("contact-sheet"), "Put away");
    await press(() => row("contact-sheet"), "Bring back");
    await press(() => row("contact-sheet"), "Undo last change");
    await wait(() => changes.late.state === "undone", "Undo last change");
    const choice = await wait(() => section().querySelector("select"), "the choice is missing");
    check([...choice.options].map(o => o.text).join() === "On,Ask me first,Off" && choice.value === "on", "three ways to learn");
    choice.value = "ask";
    choice.dispatchEvent(new Event("change"));
    await wait(() => mode === "ask" && section().querySelector("select").value === "ask", "the choice was not saved");
    check(posts.join() === "undo,undo,undo,accept,lock,unlock,put_away,bring_back,undo,mode", "sent: " + posts);

    // Coming back to the chat, the undone line stays undone. A later lesson joins without a reload.
    if (innerWidth !== 390) return "ok";
    changes.late.state = "done";
    answer.notices = [{ kind: "memory_saved", text: "Saved a note to memory." }];
    under.splice(0, 1, "late");
    location.hash = "#/";
    await wait(() => document.querySelector(".chat-thread")?.innerText.includes("Saved a note"), "the chat did not open again");
    answer.notices.push({ kind: "skill_learned", text: "Learned: contact-sheet" });
    await wait(() => lines().length === 1, "the lesson of a look back did not appear in the open chat", 14000);
    const view = $("#view-host");
    check(view.scrollHeight - view.clientHeight - view.scrollTop < 52, "the lesson of a look back came out of sight");
    return "ok";
  } finally {
    window.fetch = original;
    document.querySelectorAll("dialog[open]").forEach(d => d.close());
    location.hash = "#/settings";
  }
})()
