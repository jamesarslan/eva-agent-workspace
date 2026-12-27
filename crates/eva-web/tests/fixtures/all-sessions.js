(async () => {
  const { sessionList, tellList } = await import("/ui/session-list.js");
  const { renderSessions } = await import("/ui/view-sessions.js");
  const check = (v, why) => { if (!v) throw Error(why); };
  const until = async (ready, why) => {
    for (let i = 0; i < 200; i++) { const v = ready(); if (v) return v; await new Promise(done => setTimeout(done, 20)); }
    throw Error("never: " + why);
  };
  const fits = node => {
    for (const n of [document.documentElement, node, ...node.querySelectorAll(".session-row, .session-detail, .session-list-search")]) {
      if (n.clientWidth) check(n.scrollWidth <= n.clientWidth + 1, "overflow in " + n.className);
    }
  };
  const button = (node, text) => [...node.querySelectorAll("button")].find(b => b.textContent === text && !b.disabled);
  const type = (node, value) => { node.value = value; node.dispatchEvent(new Event("input", { bubbles: true })); };

  // The list alone, as the card of another computer uses it.
  const asked = [], opened = [];
  let answer = null;
  const row = (id, more) => ({ id, harness: "OMP", title: "Session " + id, project: "demo-repo", updated: "2026-12-01T10:00:00Z", running: false, can_continue: true, ...more });
  const load = find => { asked.push(find); return new Promise((give, fail) => { answer = { give, fail }; }); };
  const list = sessionList({ load, open: session => opened.push(session.id) });
  document.querySelector(".sessions-view").parentElement.append(list);
  const rows = () => [...list.querySelectorAll(".session-row")];
  check(JSON.stringify(asked) === "[{}]", "nothing chosen is nothing asked: " + JSON.stringify(asked));
  answer.give({ sessions: [row("a", { running: true }), row("b", { title: "Long " + "x".repeat(300) })], next: "17-b" });
  await until(() => rows().length === 2, "first page");
  check(rows()[0].querySelector(".session-running")?.textContent === "Running" && !rows()[1].querySelector(".session-running"), "running mark");
  check(rows()[0].textContent.includes("demo-repo"), "project");
  fits(list);
  button(list, "Show earlier ones").click();
  check(JSON.stringify(asked[1]) === '{"before":"17-b"}', "next page");
  answer.fail(Error("The other computer does not answer."));
  await until(() => list.textContent.includes("does not answer"), "error");
  check(rows().length === 2, "an error took the list away");
  button(list, "Try again").click();
  check(asked[2].before === "17-b", "try the same page again");
  answer.give({ sessions: [row("b"), row("c")], next: null });
  await until(() => rows().length === 3, "a session twice or none");
  check(document.activeElement === rows()[2] && !button(list, "Show earlier ones"), "the keyboard goes to what is new");
  const slow = asked.length;
  const [words, form, program] = [list.querySelector("input"), list.querySelector("form"), list.querySelector("select")];
  type(words, "  pears ");
  form.requestSubmit();
  const late = answer;
  type(words, "apples");
  program.value = "Codex";
  program.dispatchEvent(new Event("change"));
  check(JSON.stringify(asked.slice(slow)) === '[{"words":"pears"},{"words":"apples","harness":"Codex"}]', JSON.stringify(asked.slice(slow)));
  answer.give({ sessions: [], next: null });
  await until(() => list.textContent.includes("No session fits. Eva looked at the newest 400 of each program."), "nothing found");
  late.give({ sessions: [row("late")], next: null });
  await new Promise(done => setTimeout(done, 60));
  check(!rows().length, "a late answer replaced the newer one");
  type(words, "");
  form.requestSubmit();
  answer.give({ sessions: [row("a"), row("b")], next: null });
  await until(() => rows().length === 2, "back");
  rows()[1].focus();
  tellList(list, { selected: "b", changed: { id: "b", ended: true } });
  check(document.activeElement === rows()[1] && rows()[1].ariaPressed === "true" && rows()[1].textContent.includes("Ended"), "a change took the focus");
  rows()[1].click();
  check(opened.join() === "b", "open");
  list.remove();

  // The page with the sessions of every folder.
  let view = document.querySelector(".sessions-view");
  const $ = sel => view.querySelector(sel);
  await until(() => view.querySelectorAll(".session-row").length === 3, "example sessions");
  check($('.session-reach [aria-pressed="true"]').textContent === "All folders", "every folder first");
  const at = name => [...view.querySelectorAll(".session-row")].find(r => r.textContent.includes(name));
  type($("input[type=search]"), "destructive drops");
  await until(() => view.querySelectorAll(".session-row").length === 1 && at("migration"), "words of a first message");
  at("migration").click();
  await until(() => $(".session-turn"), "turns");
  check($(".session-still-open").textContent === "This session is still open in Codex. Go on there, or start a new chat with its history.", "open elsewhere");
  check(!button(view, "Continue") && !$('[data-session-action="resume"]') && button(view, "Start a new chat with its history"), "a running session was offered");
  fits(view);
  type($("input[type=search]"), "");
  $("form").requestSubmit();
  await until(() => view.querySelectorAll(".session-row").length === 3, "all again");

  // Continue asks again whether it is open, and starts it in its project without the project's own settings.
  const real = window.fetch, sent = [];
  let open = true, own = [];
  const json = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  window.fetch = async (url, options = {}) => {
    const path = new URL(url, location.href).pathname, body = options.body ? JSON.parse(options.body) : null;
    if (path === "/api/local/work-sessions" && body) { sent.push(body); return json({ session: { id: "ws_new" } }); }
    if (path === "/api/local/work-sessions") return json({ sessions: own });
    if (path === "/api/local/projects") return json({ projects: [{ id: "p1", folder: "/home/user/demo-repo" }] });
    if (path === "/api/local/sessions/carry") { sent.push(body); return json({ id: "carry-1", thread: { id: "t1" } }); }
    if (path.endsWith("/resume") && open) return json({ error: "This session is still open in Claude Code. Go on there, or start a new chat with its history.", code: "still_open" }, 409);
    return real(url, options);
  };
  const went = [], note = event => { const to = new URL(event.newURL).hash; if (/^#[/](work|chat)[/]/.test(to)) went.push(to); };
  window.addEventListener("hashchange", note);
  const again = async () => {
    location.hash = "#/sessions";
    await until(() => (view = document.querySelector(".sessions-view")) && at("build script"), "back to the list");
    at("build script").click();
    await until(() => button(view, "Continue"), "continue");
  };
  try {
    await again();
    button(view, "Continue").focus();
    button(view, "Continue").click();
    await until(() => $(".session-detail").textContent.includes("still open in Claude Code"), "opened since the list was made");
    check(!sent.length && document.activeElement === button(view, "Continue"), "a session was started twice");
    open = false;
    const id = at("build script").dataset.sessionId;
    button(view, "Continue").click();
    await until(() => went.length === 1, "work session");
    check(went[0] === "#/work/s/ws_new" && sent[0].project_id === "p1" && !sent[0].cwd && sent[0].harness === "claude" &&
      sent[0].resume_session_id === id && sent[0].worktree === false && sent[0].preset === "", JSON.stringify(sent[0]));
    // Eva had it in Work before: opened there again, but not while another program has it.
    own = [{ id: "ws_old", harness_session_id: id, status: "ended" }, { id: "ws_own", harness_session_id: id, status: "interrupted", live: false }];
    open = true;
    await again();
    button(view, "Continue").click();
    await until(() => $(".session-detail").textContent.includes("still open in Claude Code"), "own session open elsewhere");
    check(went.length === 1, "Eva's own session was opened while another program had it");
    open = false;
    button(view, "Continue").click();
    await until(() => went.length === 2, "own session");
    check(went[1] === "#/work/s/ws_own" && sent.length === 1, "Eva's own session was opened a second time");
    await again();
    button(view, "Start a new chat with its history").click();
    await until(() => went.length === 3, "chat");
    check(went[2] === "#/chat/eva/t1" && JSON.stringify(sent[1]) === JSON.stringify({ folder: "/home/user/demo-repo", id, agent: "eva" }), JSON.stringify(sent[1]));
    // Open in Eva's own Work: that is where it goes on, whatever the list says about its program.
    await again();
    open = true;
    own = [{ id: "ws_live", harness_session_id: at("migration").dataset.sessionId, status: "idle", live: true }];
    at("migration").click();
    await until(() => $(".session-detail")?.textContent.includes("Codex") && button(view, "Continue"), "open in Work");
    check(!$(".session-still-open"), "sent to another program");
    button(view, "Continue").click();
    await until(() => went.length === 4, "to Work");
    check(went[3] === "#/work/s/ws_live" && sent.length === 2, went[3]);
  } finally {
    window.fetch = real;
    window.removeEventListener("hashchange", note);
  }
  await again();

  // Earlier turns come in front of the newest ones. A session without its folder can only be read.
  const host = document.createElement("div");
  view.parentElement.append(host);
  const session = { id: "old", session_id: "s", harness: "OMP", title: "Old one", folder: "/home/user/gone", folder_missing: true, can_continue: true, updated: "2026-12-01T10:00:00Z" };
  window.fetch = async url => {
    const at = new URL(url, location.href);
    return at.searchParams.has("before") ? json({ id: "old", first: 0, turns: [{ speaker: "user", text: "The very first" }] }) : json({ sessions: [session], next: null });
  };
  try {
    const props = { onSelectSession: (id, folder) => {
      check(id === "old" && folder === "/home/user/gone", "its own folder");
      props.selectedId = id;
      props.detailData = { ...session, first: 1, total_turns: 2, turns: [{ speaker: "assistant", text: "The newest" }] };
      renderSessions(host, props);
    } };
    renderSessions(host, props);
    (await until(() => host.querySelector(".session-row"), "row")).click();
    check(host.querySelector(".session-still-open").textContent === "Its folder is gone, so it can only be read." &&
      !host.querySelector("[data-session-action]"), "a session without a folder was offered");
    button(host.querySelector(".session-detail"), "Show earlier ones").click();
    await until(() => host.querySelectorAll(".session-turn").length === 2, "earlier turns");
    check(host.querySelector(".session-turn").textContent.includes("The very first") && !button(host.querySelector(".session-detail"), "Show earlier ones"), "order of turns");
    check(host.querySelector(".session-turns-heading").textContent === "2 turns", "count");
    fits(host);
  } finally {
    window.fetch = real;
    host.remove();
  }
  return "ok";
})()
